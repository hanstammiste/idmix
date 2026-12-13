//! Background worker that keeps a connection to the device, mirrors its controls,
//! streams meters and keeps the saved state in sync. The UI sends [`Cmd`]s and
//! receives [`Event`]s.

use std::collections::HashMap;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::thread;
use std::time::{Duration, Instant};

use crate::controls::{Ctl, METER_INPUTS, METER_MIXES, METER_OUTPUTS, Value, meter_db};
use crate::state::{self, Snapshot};
use crate::usb::{Device, Param, Transport};

const POLL: Duration = Duration::from_millis(10);
const METER_EVERY: Duration = Duration::from_millis(40);
const SAVE_EVERY: Duration = Duration::from_secs(1);
const SG_POLL: Duration = Duration::from_millis(250);
const RECONNECT_EVERY: Duration = Duration::from_secs(1);
const READY_TIMEOUT: Duration = Duration::from_secs(10);

// Meters is large on purpose: fixed arrays avoid a per-frame allocation at 25 Hz.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone)]
pub enum Event {
    Connected { serial: String, firmware: String, demo: bool },
    /// Device missing or lost; the string says why.
    Disconnected(String),
    Value(Ctl, Value),
    /// Device parameter records; slots 4..=7 are EQ, slot 1 is mic variable phase.
    DspState { input: u8, slot: u8, band: crate::dsp::Band },
    /// Levels in dBFS.
    Meters { inputs: [f64; METER_INPUTS.1 as usize], mixes: [f64; METER_MIXES.1 as usize], outputs: [f64; METER_OUTPUTS.1 as usize] },
    /// The saved settings differ from the device's. Nothing is saved or written until
    /// the UI answers with [`Cmd::Sync`].
    SyncNeeded { differences: Vec<String> },
    /// Settings are in agreement (no prompt needed); the UI can show the controls.
    Ready,
    /// A sync finished; the string says what happened. The UI can show the controls.
    Synced(String),
    /// A host-side operation failed without losing the device connection.
    Error(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SyncChoice {
    /// Keep the device's settings and save them.
    FromDevice,
    /// Write the saved settings to the device.
    ToDevice,
    /// Touch neither; don't save during this connection.
    Skip,
}

#[derive(Debug, Clone, Copy)]
pub enum Cmd {
    /// Use an in-memory device until quitting; ignored while connected.
    Demo,
    Set(Ctl, Value),
    Sync(SyncChoice),
    /// Program one input EQ band (slot 4..=7); `bypass` uploads a flat band.
    EqBand { input: u8, slot: u8, band: crate::dsp::Band, bypass: bool },
    /// Program the variable-phase / polarity slot of a mic input. `kind` is `AllPass1`,
    /// `AllPass2` or `Bypass` (phase off); polarity applies either way.
    Apf { input: u8, kind: crate::dsp::FilterType, phase: f64, polarity: bool },
    /// Save and stop; the thread exits after this.
    Quit,
}

/// Hardware writes happen only when `IDMIX_ENABLE_WRITES` is set; otherwise the
/// session only reads and UI changes snap back to the device's value.
pub fn writes_enabled() -> bool {
    std::env::var_os("IDMIX_ENABLE_WRITES").is_some()
}

/// Starts the worker thread. `emit` is called from that thread. Send [`Cmd::Quit`] and
/// join the handle before exiting, so the last changes are saved.
/// `demo` starts straight in the simulated iD2, before any USB device is opened.
pub fn spawn(demo: bool, emit: impl Fn(Event) + Send + 'static) -> (Sender<Cmd>, thread::JoinHandle<()>) {
    let (tx, rx) = channel();
    let handle = thread::Builder::new()
        .name("idmix-device".into())
        .spawn(move || run(&rx, &emit, demo))
        .expect("spawning the device thread");
    (tx, handle)
}

fn run(rx: &Receiver<Cmd>, emit: &dyn Fn(Event), mut demo: bool) {
    let by_param: HashMap<Param, Ctl> = Ctl::all().into_iter().map(|c| (c.param(), c)).collect();
    let mut last_error = String::new();
    loop {
        // Once demo is requested, leave subsequent commands for its connection.
        while !demo {
            let Ok(cmd) = rx.try_recv() else { break };
            match cmd {
                Cmd::Quit => return,
                Cmd::Demo => demo = true,
                _ => {}
            }
        }
        let opened = if demo {
            Conn::connect(Box::new(crate::demo::DemoDevice::default()), true, emit)
        } else {
            Conn::open(emit)
        };
        match opened {
            Ok(mut conn) => {
                last_error.clear();
                let Some(reason) = conn.serve(rx, &by_param) else { return };
                emit(Event::Disconnected(reason));
            }
            Err(e) => {
                // Only report changes so the UI isn't flooded once a second.
                let msg = e.to_string();
                if msg != last_error {
                    emit(Event::Disconnected(msg.clone()));
                    last_error = msg;
                }
            }
        }
        // Drop ordinary commands issued while disconnected, but retain demo requests.
        match rx.recv_timeout(RECONNECT_EVERY) {
            Err(RecvTimeoutError::Disconnected) | Ok(Cmd::Quit) => return,
            Ok(Cmd::Demo) => demo = true,
            _ => {}
        }
    }
}

#[derive(PartialEq, Eq)]
enum Persist {
    /// Waiting for the user to pick a sync direction.
    Undecided,
    Save,
    Off,
}

struct Conn<'a> {
    dev: Box<dyn Transport>,
    emit: &'a dyn Fn(Event),
    serial: String,
    /// Raw bytes of every control, as last read from the device.
    values: HashMap<Ctl, Vec<u8>>,
    persist: Persist,
    dirty: bool,
    demo: bool,
    writes: bool,
}

type Res<T> = crate::usb::Result<T>;

impl<'a> Conn<'a> {
    fn open(emit: &'a dyn Fn(Event)) -> Res<Self> {
        Self::connect(Box::new(Device::open()?), false, emit)
    }

    fn connect(dev: Box<dyn Transport>, demo: bool, emit: &'a dyn Fn(Event)) -> Res<Self> {
        let raw = dev.get(Param::new(0, 0, 1), 32)?;
        let serial = String::from_utf8_lossy(raw.split(|&b| b == 0).next().unwrap_or_default()).into_owned();
        let start = Instant::now();
        while dev.get(Param::new(0, 0, 0), 1)?.first().copied().unwrap_or(0) == 0 && start.elapsed() < READY_TIMEOUT {
            thread::sleep(POLL);
        }
        let serial = if serial.is_empty() { dev.serial().unwrap_or_default().to_owned() } else { serial };
        emit(Event::Connected {
            serial: serial.clone(),
            firmware: if demo { "demo".into() } else { format!("{}.{:02x}", dev.version() >> 8, dev.version() & 0xff) },
            demo,
        });
        let mut conn = Conn {
            dev,
            emit,
            serial,
            values: HashMap::new(),
            persist: if demo { Persist::Off } else { Persist::Undecided },
            dirty: false,
            demo,
            writes: writes_enabled() || demo,
        };
        for ctl in Ctl::all() {
            conn.read(ctl)?;
        }
        for input in 0..crate::controls::INPUTS {
            for slot in 4..=7 {
                conn.read_dsp(input, slot)?;
            }
            if input < crate::controls::MIC_INPUTS {
                conn.read_dsp(input, 1)?;
            }
        }
        if demo {
            emit(Event::Ready);
        } else {
            conn.check_saved();
        }
        Ok(conn)
    }

    fn read(&mut self, ctl: Ctl) -> Res<()> {
        let raw = if let Ctl::HpfFreq(_) = ctl {
            let bytes = self.dev.get(ctl.param(), 8)?;
            let Some(band) = crate::dsp::parse_record(&bytes) else { return Ok(()) };
            ctl.kind().encode(Value::Int(band.freq as i32))
        } else {
            self.dev.get(ctl.param(), ctl.kind().size())?
        };
        if let Some(v) = ctl.kind().decode(&raw) {
            (self.emit)(Event::Value(ctl, v));
            if (ctl.syncable() || ctl == Ctl::MonitorVolume) && self.values.get(&ctl) != Some(&raw) {
                self.dirty = true;
            }
            self.values.insert(ctl, raw);
        }
        Ok(())
    }

    fn read_dsp(&self, input: u8, slot: u8) -> Res<()> {
        if let Some(band) = crate::dsp::parse_record(&self.dev.get(Param::new(7, input, slot + 6), 8)?) {
            (self.emit)(Event::DspState { input, slot, band });
        }
        Ok(())
    }

    fn write(&mut self, ctl: Ctl, v: Value) -> Res<()> {
        let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
        eprintln!("idmix: {}.{:03} write {ctl:?} = {v:?}", t.as_secs() % 100_000, t.subsec_millis());
        if !self.demo && ctl == Ctl::SampleRate {
            return self.write_sample_rate(v.as_int());
        }
        if !self.demo && ctl == Ctl::ClockSource {
            return self.write_clock_source(v.as_int());
        }
        if let Ctl::HpfFreq(a) = ctl {
            if a >= crate::controls::MIC_INPUTS {
                return Ok(());
            }
            let freq = v.as_int();
            // Readback can exceed the editable range; don't silently replace it during restore.
            if !(20..=250).contains(&freq) { return self.read(ctl); }
            self.write_hpf(a, freq)?;
            self.values.insert(ctl, ctl.kind().encode(Value::Int(freq)));
            self.dirty = true;
            return self.read(ctl);
        }
        self.dev.set(ctl.param(), &ctl.kind().encode(v))?;
        // Re-read so everyone sees what the device actually holds.
        self.read(ctl)?;
        if ctl == Ctl::SgTrigger {
            self.read(Ctl::SgStatus)?;
        }
        Ok(())
    }

    #[cfg(test)]
    fn hpf_freq(&self, input: u8) -> i32 {
        let ctl = Ctl::HpfFreq(input);
        self.values.get(&ctl).and_then(|raw| ctl.kind().decode(raw))
            .map_or(crate::controls::HPF_DEFAULT_HZ, |v| v.as_int())
    }

    fn write_hpf(&self, input: u8, freq: i32) -> Res<()> {
        let band = crate::dsp::Band {
            kind: crate::dsp::FilterType::HighPass2,
            freq: f64::from(freq),
            gain_db: 0.0,
            q: 0.707,
        };
        self.dev.set(Param::new(7, input, 6), &crate::dsp::record(&band))?;
        for payload in crate::dsp::hpf_payloads(band.freq) {
            self.dev.upload_coeffs(Param::new(7, input, 0x1d), &payload)?;
        }
        Ok(())
    }

    /// The clock selector is a UAC class control owned by snd-usb-audio, which exposes it as an
    /// ALSA control; going through ALSA avoids fighting the driver over the interface.
    fn write_clock_source(&mut self, source: i32) -> Res<()> {
        let locked = self.values.get(&Ctl::DigitalLock).is_some_and(|v| v.first() == Some(&1));
        if source == 1 && !locked {
            // Without a locked optical signal the iD2 would have no clock and audio would stop.
            eprintln!("idmix: not switching to the optical clock: no locked optical signal");
        } else {
            // shortcut: assumes the ALSA card id is "iD2"; look the card up by USB id if a second iD2 is connected.
            if let Err(e) = run_helper("amixer", &["-q", "-c", "iD2", "cset", "name=Audient Clock Selector Clock Source", &source.to_string()]) {
                (self.emit)(Event::Error(format!("Changing the clock source failed: {e}")));
            }
        }
        // Re-read so the UI shows what the device actually uses.
        self.read(Ctl::ClockSource)
    }

    /// PipeWire opens the iD2 at its graph rate, so the rate is set there: immediately through
    /// `clock.force-rate`, and in a config file of idmix's own so it survives restarts.
    /// 48 kHz (PipeWire's default) removes the file instead.
    fn write_sample_rate(&mut self, rate: i32) -> Res<()> {
        if !crate::controls::SAMPLE_RATES.iter().any(|c| c.1 == rate) {
            return self.read(Ctl::SampleRate);
        }
        if let Some(file) = crate::state::config_dir()
            .and_then(|d| d.parent().map(|c| c.join("pipewire/pipewire.conf.d/idmix-rate.conf")))
        {
            let r = if rate == 48000 {
                std::fs::remove_file(&file).or_else(|e| if e.kind() == std::io::ErrorKind::NotFound { Ok(()) } else { Err(e) })
            } else {
                let text = format!(
                    "# Written by idmix (Device → Sample rate). Choose 48 kHz there to remove it.\n\
                     context.properties = {{\n    default.clock.rate = {rate}\n    default.clock.allowed-rates = [ {rate} ]\n}}\n"
                );
                let tmp = file.with_extension("tmp");
                std::fs::create_dir_all(file.parent().unwrap_or(&file))
                    .and_then(|()| std::fs::write(&tmp, text))
                    .and_then(|()| std::fs::rename(&tmp, &file))
            };
            if let Err(e) = r {
                (self.emit)(Event::Error(format!("Saving the sample rate for PipeWire failed: {e}")));
            }
        }
        let force = if rate == 48000 { 0 } else { rate };
        if let Err(e) = run_helper("pw-metadata", &["-n", "settings", "0", "clock.force-rate", &force.to_string()]) {
            (self.emit)(Event::Error(format!("Changing the sample rate failed: {e}")));
        }
        // PipeWire reopens the device asynchronously; the rate shows up on a later read.
        self.read(Ctl::SampleRate)
    }

    fn write_apf(&mut self, input: u8, kind: crate::dsp::FilterType, phase: f64, polarity: bool) -> Res<()> {
        let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
        eprintln!("idmix: {}.{:03} write phase input {input} {kind:?} {phase} polarity={polarity}", t.as_secs() % 100_000, t.subsec_millis());
        self.dev.set(Param::new(7, input, 7), &crate::dsp::apf_record(kind, phase))?;
        for payload in crate::dsp::apf_payloads(kind, phase, polarity) {
            self.dev.upload_coeffs(Param::new(7, input, 0x1d), &payload)?;
        }
        Ok(())
    }

    fn write_eq(&mut self, input: u8, slot: u8, band: &crate::dsp::Band, bypass: bool) -> Res<()> {
        let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
        eprintln!("idmix: {}.{:03} write EQ input {input} slot {slot} {band:?} bypass={bypass}", t.as_secs() % 100_000, t.subsec_millis());
        self.dev.set(Param::new(7, input, slot + 6), &crate::dsp::record(band))?;
        for payload in crate::dsp::user_band_payloads(slot, band, bypass) {
            self.dev.upload_coeffs(Param::new(7, input, 0x1d), &payload)?;
        }
        Ok(())
    }

    /// Saved controls whose decoded value differs from the device's.
    fn differences(&self, saved: &Snapshot) -> Vec<(Ctl, Value)> {
        let mut out: Vec<(Ctl, Value)> = self
            .values
            .iter()
            .filter(|(ctl, _)| ctl.syncable())
            .filter_map(|(&ctl, raw)| {
                let k = ctl.kind();
                let bytes = saved.get(&ctl.param())?;
                let want = if matches!(ctl, Ctl::HpfFreq(_)) {
                    Value::Int(crate::dsp::parse_record(bytes)?.freq as i32)
                } else {
                    k.decode(bytes)?
                };
                let actual = k.decode(raw)?;
                let equal = match ctl {
                    Ctl::Send { .. } | Ctl::MixMaster(_) => {
                        let (a, b) = (actual.as_f64(), want.as_f64());
                        (a <= -120.0 && b <= -120.0) || (a - b).abs() <= 0.05
                    }
                    _ => actual == want,
                };
                (!equal).then_some((ctl, want))
            })
            .collect();
        out.sort_by_key(|(c, _)| c.label());
        out
    }

    fn check_saved(&mut self) {
        if self.demo {
            return;
        }
        match state::load(&self.serial) {
            None => (self.emit)(Event::SyncNeeded { differences: Vec::new() }),
            Some(saved) => {
                if let Err(e) = self.recall_volume(&saved) {
                    eprintln!("idmix: volume recall failed: {e}");
                }
                let diff = self.differences(&saved);
                // The UI adds EQ differences before choosing the existing sync direction.
                let differences = diff.iter().map(|(c, want)| {
                    let actual = self.values.get(c).and_then(|raw| c.kind().decode(raw)).unwrap();
                    format!("{}: iD2 {}, saved {}", c.label(), c.format_value(actual), c.format_value(*want))
                }).collect();
                (self.emit)(Event::SyncNeeded { differences });
            }
        }
    }

    /// Volume Recall (as in the vendor app): when the iD2's recall flag is on, put the monitor
    /// level back to the last one idmix saved, up or down.
    fn recall_volume(&mut self, saved: &Snapshot) -> Res<()> {
        if self.demo {
            return Ok(());
        }
        let flag = |raw: Option<&Vec<u8>>| raw.is_some_and(|v| v.first() == Some(&1));
        let device_on = flag(self.values.get(&Ctl::VolumeRecall));
        // The iD2 may boot with the flag off (standalone state); idmix's saved flag counts too.
        let on = device_on || flag(saved.get(&Ctl::VolumeRecall.param()));
        if on && !device_on && self.writes {
            self.write(Ctl::VolumeRecall, Value::Bool(true))?;
        }
        let want = saved.get(&Ctl::MonitorVolume.param()).and_then(|raw| Ctl::MonitorVolume.kind().decode(raw));
        match want {
            Some(v) if on && self.writes && self.values.get(&Ctl::MonitorVolume) != saved.get(&Ctl::MonitorVolume.param()) => {
                self.write(Ctl::MonitorVolume, v)
            }
            _ => Ok(()),
        }
    }

    fn save(&mut self) {
        if self.demo || self.persist != Persist::Save {
            return;
        }
        // The monitor level is never synced, but kept for Volume Recall.
        let snap: Snapshot = self
            .values
            .iter()
            .filter(|(c, _)| c.syncable() || **c == Ctl::MonitorVolume)
            .map(|(c, raw)| {
                let bytes = if matches!(c, Ctl::HpfFreq(_)) {
                    let band = crate::dsp::Band { kind: crate::dsp::FilterType::HighPass2, freq: c.kind().decode(raw).unwrap().as_f64(), gain_db: 0.0, q: 0.707 };
                    crate::dsp::record(&band).to_vec()
                } else {
                    raw.clone()
                };
                (c.param(), bytes)
            })
            .collect();
        match state::save(&self.serial, &snap) {
            Ok(()) => self.dirty = false,
            Err(e) => eprintln!("idmix: saving settings failed: {e}"),
        }
    }

    fn sync(&mut self, choice: SyncChoice) -> Res<()> {
        if self.persist != Persist::Undecided {
            return Ok(());
        }
        let msg = match choice {
            SyncChoice::FromDevice => {
                self.persist = Persist::Save;
                self.save();
                "Saved the iD2's current settings.".to_owned()
            }
            SyncChoice::ToDevice if self.writes => {
                let saved = state::load(&self.serial).unwrap_or_default();
                let diff = self.differences(&saved);
                for &(ctl, v) in &diff {
                    self.write(ctl, v)?;
                }
                let left = self.differences(&saved).len();
                self.persist = Persist::Save;
                self.save();
                if left == 0 {
                    format!("Restored {} settings to the iD2.", diff.len())
                } else {
                    format!("Restored {} settings; {left} were not accepted by the iD2.", diff.len() - left)
                }
            }
            SyncChoice::ToDevice | SyncChoice::Skip => {
                self.persist = Persist::Off;
                "Not syncing: changes in this session won't be saved.".to_owned()
            }
        };
        (self.emit)(Event::Synced(msg));
        Ok(())
    }

    /// Runs until the device fails (returns the reason) or the app quits (returns None).
    fn serve(&mut self, rx: &Receiver<Cmd>, by_param: &HashMap<Param, Ctl>) -> Option<String> {
        let result = self.serve_connected(rx, by_param);
        self.save();
        result
    }

    fn serve_connected(&mut self, rx: &Receiver<Cmd>, by_param: &HashMap<Param, Ctl>) -> Option<String> {
        let mut next_meter = Instant::now();
        let mut next_save = Instant::now() + SAVE_EVERY;
        let mut next_sg = Instant::now();
        loop {
            let first = match rx.recv_timeout(POLL) {
                Ok(cmd) => Some(cmd),
                Err(RecvTimeoutError::Timeout) => None,
                Err(RecvTimeoutError::Disconnected) => return None,
            };
            // A fader drag queues many writes: keep only the newest value per control.
            let mut cmds: Vec<Cmd> = first.into_iter().chain(rx.try_iter()).collect();
            let mut seen = std::collections::HashSet::new();
            cmds.reverse();
            let mut seen_eq = std::collections::HashSet::new();
            cmds.retain(|c| match c {
                Cmd::Set(ctl, _) => seen.insert(*ctl),
                Cmd::EqBand { input, slot, .. } => seen_eq.insert((*input, *slot)),
                Cmd::Apf { input, .. } => seen_eq.insert((*input, 1)),
                _ => true,
            });
            cmds.reverse();
            let mut r = Ok(());
            let mut quit = false;
            for cmd in cmds {
                r = r.and_then(|()| match cmd {
                    Cmd::Set(ctl, v) if self.writes && !ctl.read_only() => self.write(ctl, v),
                    // Re-read so the UI snaps back to the device's value.
                    Cmd::Set(ctl, _) => self.read(ctl),
                    Cmd::Sync(choice) => self.sync(choice),
                    Cmd::EqBand { input, slot, band, bypass } if self.writes => self.write_eq(input, slot, &band, bypass),
                    Cmd::EqBand { .. } => Ok(()),
                    Cmd::Apf { input, kind, phase, polarity } if self.writes => self.write_apf(input, kind, phase, polarity),
                    Cmd::Apf { .. } => Ok(()),
                    Cmd::Demo => Ok(()),
                    Cmd::Quit => {
                        quit = true;
                        Ok(())
                    }
                });
            }
            // Pick up changes still queued on the device, so a quit saves them too.
            let r = r.and_then(|()| self.drain_changes(by_param));
            if quit {
                return None;
            }
            if let Err(e) = r {
                return Some(e.to_string());
            }
            let now = Instant::now();
            if now >= next_meter {
                next_meter = now + METER_EVERY;
                match meters(self.dev.as_ref()) {
                    Ok(m) => (self.emit)(m),
                    Err(e) => return Some(e.to_string()),
                }
            }
            // During a Smartgain run, follow its progress directly instead of relying on
            // change notifications: results and gains first, status last.
            if now >= next_sg && self.values.get(&Ctl::SgStatus).is_some_and(|v| v.first() == Some(&1)) {
                next_sg = now + SG_POLL;
                let ctls = (0..crate::controls::MIC_INPUTS)
                    .flat_map(|a| [Ctl::SgResult(a), Ctl::Gain(a), Ctl::SgArmed(a)])
                    .chain([Ctl::SgStatus]);
                for ctl in ctls {
                    if let Err(e) = self.read(ctl) {
                        return Some(e.to_string());
                    }
                }
            }
            if now >= next_save {
                next_save = now + SAVE_EVERY;
                // The clock follows PipeWire and the optical input without change notifications.
                for ctl in [Ctl::SampleRate, Ctl::ClockSource, Ctl::DigitalLock] {
                    let changed = self.dev.get(ctl.param(), ctl.kind().size()).map(|raw| self.values.get(&ctl) != Some(&raw));
                    if let Err(e) = changed.and_then(|c| if c { self.read(ctl) } else { Ok(()) }) {
                        return Some(e.to_string());
                    }
                }
                if self.dirty {
                    self.save();
                }
            }
        }
    }

    /// The device queues the address of every parameter that changes (front panel,
    /// other software, our own writes). One entry per request; cs 0xff ends the queue.
    fn drain_changes(&mut self, by_param: &HashMap<Param, Ctl>) -> Res<()> {
        for _ in 0..64 {
            let e = self.dev.pending_changes(4)?;
            let [cs, ch, _, unit] = e[..] else { return Ok(()) };
            if cs == 0xff {
                return Ok(());
            }
            if let Some(&ctl) = by_param.get(&Param::new(unit, ch, cs)) {
                self.read(ctl)?;
            } else if unit == 7 && ch < crate::controls::INPUTS
                && ((10..=13).contains(&cs) || (cs == 7 && ch < crate::controls::MIC_INPUTS))
            {
                self.read_dsp(ch, cs - 6)?;
            }
        }
        Ok(())
    }
}

fn run_helper(program: &str, args: &[&str]) -> std::io::Result<()> {
    use std::process::{Command, Stdio};
    // Runs on the device worker, but must also bound shutdown's join of that worker.
    let mut child = Command::new(program).args(args).stdin(Stdio::null()).stdout(Stdio::null()).spawn()?;
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => return Ok(()),
            Ok(Some(status)) => return Err(std::io::Error::other(format!("{program} exited with {status}"))),
            Ok(None) if Instant::now() < deadline => thread::sleep(POLL),
            result => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(match result {
                    Err(e) => e,
                    _ => std::io::Error::new(std::io::ErrorKind::TimedOut, format!("{program} timed out")),
                });
            }
        }
    }
}

fn meter_group<const N: usize>(dev: &dyn Transport, group: u16) -> Res<[f64; N]> {
    let mut raw = [0; N];
    dev.meters(group, &mut raw)?;
    Ok(raw.map(meter_db))
}

fn meters(dev: &dyn Transport) -> Res<Event> {
    Ok(Event::Meters {
        inputs: meter_group(dev, METER_INPUTS.0)?,
        mixes: meter_group(dev, METER_MIXES.0)?,
        outputs: meter_group(dev, METER_OUTPUTS.0)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    #[test]
    fn host_helpers_report_failure_and_kill_a_hung_process() {
        let failure = run_helper("sh", &["-c", "exit 7"]).unwrap_err();
        assert!(failure.to_string().contains("exit status: 7"));
        let timeout = run_helper("sleep", &["30"]).unwrap_err();
        assert_eq!(timeout.kind(), std::io::ErrorKind::TimedOut);
    }

    #[test]
    fn sync_ignores_mixer_floor_and_wire_rounding_but_preserves_level_and_sign() {
        let emit = |_| {};
        let mut conn = Conn::connect(Box::new(crate::demo::DemoDevice::default()), true, &emit).unwrap();
        let send = Ctl::Send { mix: 0, input: 10, right: false };
        for ctl in [send, Ctl::MixMaster(2)] {
            for (actual, saved, differs) in [
                (-127.0, -128.0, false),
                (-120.0, -128.0, false),
                (0.0, -1.0 / 256.0, false),
                (0.0, 12.0 / 256.0, false),
                (0.0, 13.0 / 256.0, true),
                (-0.26, 0.26, true),
                (0.0, -0.26, true),
                (-119.0, -128.0, true),
            ] {
                conn.values.insert(ctl, ctl.kind().encode(Value::Real(actual)));
                let snapshot = [(ctl.param(), ctl.kind().encode(Value::Real(saved)))].into();
                assert_eq!(!conn.differences(&snapshot).is_empty(), differs, "{ctl:?}: {actual} vs {saved}");
            }
        }
    }

    #[test]
    fn connect_reads_enabled_hpf_without_replacing_its_record() {
        let dev = crate::demo::DemoDevice::default();
        dev.set(Ctl::Hpf(1).param(), &[1]).unwrap();
        dev.set(Param::new(7, 1, 6), &[3, 0, 126, 0, 0, 0, 181, 0]).unwrap();
        let emit = |_| {};
        let conn = Conn::connect(Box::new(dev), true, &emit).unwrap();
        assert_eq!(conn.hpf_freq(1), 126);
        assert_eq!(conn.dev.get(Param::new(7, 1, 6), 8).unwrap(), [3, 0, 126, 0, 0, 0, 181, 0]);
    }

    #[test]
    fn hpf_cutoff_record_tracks_edits_even_while_off() {
        let emit = |_| {};
        let mut conn = Conn::connect(Box::new(crate::demo::DemoDevice::default()), true, &emit).unwrap();
        let record = Param::new(7, 0, 6);
        conn.write(Ctl::HpfFreq(0), Value::Int(180)).unwrap();
        assert_eq!(conn.hpf_freq(0), 180);
        assert_eq!(conn.dev.get(record, 8).unwrap(), [3, 0, 180, 0, 0, 0, 181, 0]);

        conn.write(Ctl::Hpf(0), Value::Bool(true)).unwrap();
        assert_eq!(conn.dev.get(record, 8).unwrap(), [3, 0, 180, 0, 0, 0, 181, 0]);
        conn.write(Ctl::HpfFreq(0), Value::Int(75)).unwrap();
        assert_eq!(conn.dev.get(record, 8).unwrap(), [3, 0, 75, 0, 0, 0, 181, 0]);

        conn.write(Ctl::Hpf(0), Value::Bool(false)).unwrap();
        conn.write(Ctl::HpfFreq(0), Value::Int(999)).unwrap();
        assert_eq!(conn.hpf_freq(0), 75);
        assert_eq!(conn.hpf_freq(1), 100);
        assert_eq!(conn.dev.get(record, 8).unwrap(), [3, 0, 75, 0, 0, 0, 181, 0]);

        let saved = [(record, vec![3, 0, 180, 0, 0, 0, 181, 0])].into();
        assert_eq!(conn.differences(&saved), vec![(Ctl::HpfFreq(0), Value::Int(180))]);
        conn.write(Ctl::HpfFreq(0), Value::Int(180)).unwrap();
        assert!(conn.differences(&saved).is_empty());
    }

    #[test]
    fn high_device_hpf_cutoff_is_read_and_not_rewritten_on_enable() {
        let dev = crate::demo::DemoDevice::default();
        let record = [3, 0, 244, 1, 0, 0, 181, 0];
        dev.set(Param::new(7, 0, 6), &record).unwrap();
        let emit = |_| {};
        let mut conn = Conn::connect(Box::new(dev), true, &emit).unwrap();
        assert_eq!(conn.hpf_freq(0), 500);
        conn.write(Ctl::Hpf(0), Value::Bool(true)).unwrap();
        assert_eq!(conn.dev.get(Param::new(7, 0, 6), 8).unwrap(), record);
        conn.write(Ctl::HpfFreq(0), Value::Int(500)).unwrap();
        assert_eq!(conn.dev.get(Param::new(7, 0, 6), 8).unwrap(), record);
    }

    #[test]
    fn demo_dsp_records_follow_eq_and_phase_edits() {
        let events = RefCell::new(Vec::new());
        let emit = |e| events.borrow_mut().push(e);
        let mut conn = Conn::connect(Box::new(crate::demo::DemoDevice::default()), true, &emit).unwrap();
        let band = crate::dsp::Band { freq: 480.0, gain_db: 0.5, ..crate::dsp::USER_BAND_DEFAULTS[1] };
        conn.write_eq(9, 5, &band, true).unwrap();
        conn.read_dsp(9, 5).unwrap();
        assert!(events.borrow().iter().any(|e| matches!(e, Event::DspState { input: 9, slot: 5, band: b } if crate::dsp::record(b) == crate::dsp::record(&band))));
        conn.write_apf(0, crate::dsp::FilterType::AllPass2, 135.0, false).unwrap();
        conn.read_dsp(0, 1).unwrap();
        assert!(events.borrow().iter().any(|e| matches!(e, Event::DspState { input: 0, slot: 1, band: b } if crate::dsp::apf_phase(b).is_some_and(|p| (p - 135.0).abs() < 1.0))));
    }

    #[test]
    fn demo_session_accepts_commands_without_sync_or_external_io() {
        let events = RefCell::new(Vec::new());
        let (tx, rx) = channel();
        let band = crate::dsp::Band {
            kind: crate::dsp::FilterType::HighPass2,
            freq: 100.0,
            gain_db: 0.0,
            q: 0.707,
        };
        for cmd in [
            Cmd::Demo,
            Cmd::Set(Ctl::MonitorVolume, Value::Real(-42.0)),
            Cmd::Set(Ctl::SampleRate, Value::Int(96000)),
            Cmd::Set(Ctl::ClockSource, Value::Int(1)),
            Cmd::Set(Ctl::HpfFreq(0), Value::Int(180)),
            Cmd::Set(Ctl::Hpf(0), Value::Bool(true)),
            Cmd::EqBand { input: 0, slot: 4, band, bypass: false },
            Cmd::Apf { input: 0, kind: crate::dsp::FilterType::Bypass, phase: 0.0, polarity: true },
            Cmd::Sync(SyncChoice::FromDevice),
            Cmd::Sync(SyncChoice::ToDevice),
            Cmd::Sync(SyncChoice::Skip),
            Cmd::Demo,
            Cmd::Quit,
        ] {
            tx.send(cmd).unwrap();
        }
        run(&rx, &|e| events.borrow_mut().push(e), false);
        let events = events.into_inner();
        assert!(matches!(&events[0], Event::Connected { serial, firmware, demo: true }
            if serial == "DEMO" && firmware == "demo"));
        assert!(events.iter().any(|e| matches!(e, Event::Ready)));
        assert!(!events.iter().any(|e| matches!(e, Event::SyncNeeded { .. } | Event::Synced(_) | Event::Disconnected(_))));
        for (ctl, value) in [
            (Ctl::MonitorVolume, Value::Real(-42.0)),
            (Ctl::SampleRate, Value::Int(96000)),
            (Ctl::ClockSource, Value::Int(1)),
            (Ctl::HpfFreq(0), Value::Int(180)),
            (Ctl::Hpf(0), Value::Bool(true)),
        ] {
            let last = events.iter().rev().find_map(|e| match e {
                Event::Value(c, v) if *c == ctl => Some(*v),
                _ => None,
            });
            assert_eq!(last, Some(value), "{ctl:?}");
        }
    }
}
