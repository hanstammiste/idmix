//! Background worker that keeps a connection to the device, mirrors its controls,
//! streams meters and keeps the saved state in sync. The UI sends [`Cmd`]s and
//! receives [`Event`]s.

use std::collections::{BTreeMap, HashMap};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::thread;
use std::time::{Duration, Instant};

use crate::platform;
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

#[derive(Debug, Clone)]
pub enum PresetAction {
    List,
    Save { name: String, host: state::PresetHost, overwrite: bool },
    Apply { name: String },
}

/// Result of a preset command. Host state is returned to the frontend for adoption;
/// applying it to the UI (and uploading its optional EQ) belongs to that frontend.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PresetEvent {
    Listed(Vec<String>),
    Saved,
    /// Ask the user before sending Save again with `overwrite: true`.
    OverwriteRequired,
    Applied { host: state::PresetHost, applied: usize, remaining: usize },
}

#[derive(Debug, Clone)]
pub enum Cmd {
    /// Use an in-memory device until quitting; ignored while connected.
    Demo,
    /// Suspend or resume polling meters. Other device state still updates.
    Metering(bool),
    /// Temporarily monitor Mix A (30) or B (32); None restores the previous source.
    Audition(Option<i32>),
    Set(Ctl, Value),
    Sync(SyncChoice),
    /// Perform one preset operation, returning its result without involving the meter stream.
    Preset { action: PresetAction, reply: Sender<Result<PresetEvent, String>> },
    /// Program one input EQ band (slot 4..=7); `bypass` uploads a flat band.
    EqBand { input: u8, slot: u8, band: crate::dsp::Band, bypass: bool },
    /// Program the variable-phase / polarity slot of a mic input. `kind` is `AllPass1`,
    /// `AllPass2` or `Bypass` (phase off); polarity applies either way.
    Apf { input: u8, kind: crate::dsp::FilterType, phase: f64, polarity: bool },
    /// Save and stop; the thread exits after this.
    Quit,
}

/// Hardware writes happen only when `IDMIX_ENABLE_WRITES=1`; otherwise the
/// session only reads and UI changes snap back to the device's value.
pub fn writes_enabled() -> bool {
    std::env::var_os("IDMIX_ENABLE_WRITES").as_deref() == Some(std::ffi::OsStr::new("1"))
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
    let mut metering = true;
    let mut audition_restore = None;
    loop {
        // Once demo is requested, leave subsequent commands for its connection.
        while !demo {
            let Ok(cmd) = rx.try_recv() else { break };
            match cmd {
                Cmd::Quit => return,
                Cmd::Demo => demo = true,
                Cmd::Metering(on) => metering = on,
                Cmd::Preset { reply, .. } => preset_disconnected(reply),
                _ => {}
            }
        }
        let opened = if demo {
            Conn::connect(Box::new(crate::demo::DemoDevice::default()), true, emit)
        } else {
            Conn::open(emit, &mut audition_restore)
        };
        match opened {
            Ok(mut conn) => {
                last_error.clear();
                let Some(reason) = conn.serve(rx, &by_param, &mut metering) else { return };
                if !demo && let Some(source) = conn.audition_restore {
                    audition_restore = Some((conn.serial, source));
                }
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
            Ok(Cmd::Metering(on)) => metering = on,
            Ok(Cmd::Preset { reply, .. }) => preset_disconnected(reply),
            _ => {}
        }
    }
}

fn preset_disconnected(reply: Sender<Result<PresetEvent, String>>) {
    let _ = reply.send(Err("Connect the iD2 to use mixer presets.".into()));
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
    audition_restore: Option<i32>,
    /// Monitor level from before Reference was engaged. The device only copies the reference
    /// level into the monitor level and reads back "off", so being engaged is our state.
    reference_from: Option<Vec<u8>>,
    demo: bool,
    demo_presets: BTreeMap<String, state::Preset>,
    writes: bool,
}

type Res<T> = crate::usb::Result<T>;

impl<'a> Conn<'a> {
    fn open(emit: &'a dyn Fn(Event), audition_restore: &mut Option<(String, i32)>) -> Res<Self> {
        let mut conn = Self::connect(Box::new(Device::open()?), false, emit)?;
        conn.restore_interrupted_audition(audition_restore)?;
        conn.check_saved();
        Ok(conn)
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
            audition_restore: None,
            reference_from: None,
            demo,
            demo_presets: BTreeMap::new(),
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
            if ctl == Ctl::Reference && self.reference_from.is_some() {
                return Ok(());
            }
            // Any other monitor level (knob or fader) means we have left Reference.
            if ctl == Ctl::MonitorVolume && self.reference_from.is_some()
                && self.values.get(&Ctl::ReferenceLevel) != Some(&raw)
            {
                self.reference_from = None;
                (self.emit)(Event::Value(Ctl::Reference, Value::Bool(false)));
            }
            (self.emit)(Event::Value(ctl, v));
            if (ctl.syncable() || ctl == Ctl::MonitorVolume) && self.values.get(&ctl) != Some(&raw) {
                self.dirty = true;
            }
            self.values.insert(ctl, raw);
        }
        Ok(())
    }

    fn reference(&mut self, on: bool) -> Res<()> {
        let volume = Ctl::MonitorVolume;
        if on && self.reference_from.is_none() {
            self.read(volume)?;
            let previous = self.values.get(&volume).cloned();
            self.dev.set(Ctl::Reference.param(), &[1])?;
            self.read(volume)?;
            self.reference_from = previous;
        } else if !on && let Some(previous) = self.reference_from.take() {
            self.dev.set(volume.param(), &previous)?;
            self.read(volume)?;
        }
        (self.emit)(Event::Value(Ctl::Reference, Value::Bool(self.reference_from.is_some())));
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
        if ctl == Ctl::Reference {
            return self.reference(v.as_bool());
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

    fn write_clock_source(&mut self, source: i32) -> Res<()> {
        let locked = self.values.get(&Ctl::DigitalLock).is_some_and(|v| v.first() == Some(&1));
        if source == 1 && !locked {
            // Without a locked optical signal the iD2 would have no clock and audio would stop.
            eprintln!("idmix: not switching to the optical clock: no locked optical signal");
        } else if let Err(e) = platform::set_clock_source(source) {
            (self.emit)(Event::Error(e));
        }
        // Re-read so the UI shows what the device actually uses.
        self.read(Ctl::ClockSource)
    }

    fn write_sample_rate(&mut self, rate: i32) -> Res<()> {
        if crate::controls::SAMPLE_RATES.iter().any(|c| c.1 == rate)
            && let Err(e) = platform::set_sample_rate(rate)
        {
            (self.emit)(Event::Error(e));
        }
        // The audio stack reopens the device asynchronously; the rate shows up on a later read.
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
                let want = match ctl {
                    Ctl::Send { .. } => Value::Real(want.as_f64().min(crate::mixer::FADER_MAX)),
                    Ctl::MixMaster(_) => Value::Real(want.as_f64().min(0.0)),
                    _ => want,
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

    fn restore_interrupted_audition(&mut self, pending: &mut Option<(String, i32)>) -> Res<()> {
        if self.writes && let Some((serial, source)) = pending && *serial == self.serial {
            self.write(Ctl::MonitorSource, Value::Int(*source))?;
            *pending = None;
        }
        Ok(())
    }

    fn audition(&mut self, source: Option<i32>) -> Res<()> {
        let ctl = Ctl::MonitorSource;
        match source {
            Some(source @ (30 | 32)) if self.writes && self.persist != Persist::Undecided => {
                if self.audition_restore.is_none() {
                    let Some(previous) = self.values.get(&ctl).and_then(|b| ctl.kind().decode(b)) else { return Ok(()) };
                    self.audition_restore = Some(previous.as_int());
                }
                self.write(ctl, Value::Int(source))
            }
            None => {
                if let Some(previous) = self.audition_restore {
                    self.write(ctl, Value::Int(previous))?;
                    self.audition_restore = None;
                }
                Ok(())
            }
            _ => Ok(()),
        }
    }

    fn snapshot(&self, for_volume_recall: bool) -> Snapshot {
        self.values.iter()
            .filter(|(c, _)| c.syncable() || (for_volume_recall && **c == Ctl::MonitorVolume))
            .map(|(c, raw)| {
                let bytes = if matches!(c, Ctl::HpfFreq(_)) {
                    let band = crate::dsp::Band { kind: crate::dsp::FilterType::HighPass2, freq: c.kind().decode(raw).unwrap().as_f64(), gain_db: 0.0, q: 0.707 };
                    crate::dsp::record(&band).to_vec()
                } else if *c == Ctl::MonitorSource && let Some(previous) = self.audition_restore {
                    c.kind().encode(Value::Int(previous))
                } else {
                    raw.clone()
                };
                (c.param(), bytes)
            })
            .collect()
    }

    fn save(&mut self) {
        if self.demo || self.persist != Persist::Save {
            return;
        }
        // The monitor level is never synced, but kept for Volume Recall.
        match state::save(&self.serial, &self.snapshot(true)) {
            Ok(()) => self.dirty = false,
            Err(e) => eprintln!("idmix: saving settings failed: {e}"),
        }
    }

    fn restore(&mut self, saved: &Snapshot) -> Res<(usize, usize)> {
        let diff = self.differences(saved);
        for &(ctl, value) in &diff {
            self.write(ctl, value)?;
        }
        let remaining = self.differences(saved).len();
        Ok((diff.len() - remaining, remaining))
    }

    fn restore_preset(&mut self, mut saved: Snapshot) -> Res<(usize, usize)> {
        for ctl in [Ctl::MonitorMute, Ctl::Dim].into_iter().chain((0..crate::controls::OUTPUTS).map(Ctl::OutMute)) {
            saved.remove(&ctl.param());
        }
        for output in 0..6 {
            let ctl = Ctl::Route(output);
            if let Some(raw) = saved.get(&ctl.param())
                && ctl.kind().decode(raw).is_some_and(|v| (12..=17).contains(&v.as_int()))
                && self.values.get(&ctl) != Some(raw)
            {
                saved.remove(&ctl.param());
            }
        }
        self.restore(&saved)
    }

    fn preset(&mut self, action: PresetAction, by_param: &HashMap<Param, Ctl>) -> Res<Result<PresetEvent, String>> {
        if matches!(action, PresetAction::Apply { .. }) {
            if !self.writes {
                return Ok(Err("Cannot load a mixer preset in read-only mode. Start idmix with IDMIX_ENABLE_WRITES=1.".into()));
            }
            if self.persist == Persist::Undecided {
                return Ok(Err("Choose how to sync the iD2 before loading a mixer preset.".into()));
            }
        }
        let config = if self.demo {
            None
        } else if let Some(config) = state::config_dir() {
            Some(config)
        } else {
            return Ok(Err("Cannot find the idmix configuration folder: set HOME or XDG_CONFIG_HOME.".into()));
        };
        Ok(match action {
            PresetAction::List => match config {
                Some(config) => state::list_presets(&config).map(PresetEvent::Listed)
                    .map_err(|e| format!("Could not list mixer presets: {e}")),
                None => Ok(PresetEvent::Listed(self.demo_presets.keys().cloned().collect())),
            },
            PresetAction::Save { name, host, overwrite } => {
                let name = match state::preset_name(&name) {
                    Ok(name) => name,
                    Err(e) => return Ok(Err(format!("Could not save mixer preset: {e}"))),
                };
                if config.is_none() && !overwrite && self.demo_presets.contains_key(name) {
                    return Ok(Ok(PresetEvent::OverwriteRequired));
                }
                self.drain_changes(by_param)?;
                let preset = state::Preset { device: self.snapshot(false), host };
                if let Some(config) = config {
                    match state::save_preset(&config, name, &preset, overwrite) {
                        Ok(()) => Ok(PresetEvent::Saved),
                        Err(e) if !overwrite && e.kind() == std::io::ErrorKind::AlreadyExists => Ok(PresetEvent::OverwriteRequired),
                        Err(e) => Err(format!("Could not save mixer preset: {e}")),
                    }
                } else {
                    self.demo_presets.insert(name.to_owned(), preset);
                    Ok(PresetEvent::Saved)
                }
            }
            PresetAction::Apply { name } => {
                let preset = if let Some(config) = config {
                    state::load_preset(&config, &name)
                } else {
                    state::preset_name(&name).and_then(|name| self.demo_presets.get(name).cloned()
                        .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::NotFound, "No preset by that name.")))
                };
                match preset {
                    Ok(preset) => {
                        self.audition(None)?;
                        self.drain_changes(by_param)?;
                        let (applied, remaining) = self.restore_preset(preset.device)?;
                        Ok(PresetEvent::Applied { host: preset.host, applied, remaining })
                    }
                    Err(e) => Err(format!("Could not open mixer preset: {e}")),
                }
            }
        })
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
                let (applied, remaining) = self.restore(&saved)?;
                self.persist = Persist::Save;
                self.save();
                if remaining == 0 {
                    format!("Restored {applied} settings to the iD2.")
                } else {
                    format!("Restored {applied} settings; {remaining} were not accepted by the iD2.")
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
    fn serve(&mut self, rx: &Receiver<Cmd>, by_param: &HashMap<Param, Ctl>, metering: &mut bool) -> Option<String> {
        let result = self.serve_connected(rx, by_param, metering);
        self.save();
        result
    }

    fn serve_connected(&mut self, rx: &Receiver<Cmd>, by_param: &HashMap<Param, Ctl>, metering: &mut bool) -> Option<String> {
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
                // Keep the writes on either side of a preset operation in order.
                Cmd::Preset { .. } => {
                    seen.clear();
                    seen_eq.clear();
                    true
                }
                _ => true,
            });
            cmds.reverse();
            let mut r = Ok(());
            let mut quit = false;
            for cmd in cmds {
                r = r.and_then(|()| match cmd {
                    Cmd::Set(ctl, v) if self.writes && !ctl.read_only() => {
                        self.write(ctl, v)?;
                        if ctl == Ctl::MonitorSource { self.audition_restore = None; }
                        Ok(())
                    }
                    // Re-read so the UI snaps back to the device's value.
                    Cmd::Set(ctl, _) => self.read(ctl),
                    Cmd::Sync(choice) => self.sync(choice),
                    Cmd::Audition(source) => self.audition(source),
                    Cmd::Preset { action, reply } => match self.preset(action, by_param) {
                        Ok(result) => {
                            let _ = reply.send(result);
                            Ok(())
                        }
                        Err(e) => {
                            let _ = reply.send(Err(format!("Could not complete the mixer preset operation: {e}")));
                            Err(e)
                        }
                    },
                    Cmd::EqBand { input, slot, band, bypass } if self.writes => self.write_eq(input, slot, &band, bypass),
                    Cmd::EqBand { .. } => Ok(()),
                    Cmd::Apf { input, kind, phase, polarity } if self.writes => self.write_apf(input, kind, phase, polarity),
                    Cmd::Apf { .. } => Ok(()),
                    Cmd::Demo => Ok(()),
                    Cmd::Metering(on) => {
                        *metering = on;
                        Ok(())
                    }
                    Cmd::Quit => {
                        quit = true;
                        self.audition(None)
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
            if *metering && now >= next_meter {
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
    fn reference_toggles_back_every_time_and_a_new_level_releases_it() {
        let engaged = RefCell::new(false);
        let emit = |e| if let Event::Value(Ctl::Reference, v) = e { *engaged.borrow_mut() = v.as_bool() };
        let mut conn = Conn::connect(Box::new(crate::demo::DemoDevice::default()), true, &emit).unwrap();
        let level = |c: &Conn| c.values[&Ctl::MonitorVolume].clone();
        let (before, reference) = (level(&conn), conn.values[&Ctl::ReferenceLevel].clone());
        for _ in 0..2 {
            conn.write(Ctl::Reference, Value::Bool(true)).unwrap();
            conn.read(Ctl::Reference).unwrap();
            assert!(*engaged.borrow() && level(&conn) == reference);
            conn.write(Ctl::Reference, Value::Bool(false)).unwrap();
            assert!(!*engaged.borrow() && level(&conn) == before);
        }
        conn.write(Ctl::Reference, Value::Bool(true)).unwrap();
        conn.write(Ctl::MonitorVolume, Value::Real(-50.0)).unwrap();
        assert!(!*engaged.borrow());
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
                (-1.0, -1.0 - 1.0 / 256.0, false),
                (-1.0, -1.0 + 12.0 / 256.0, false),
                (-1.0, -1.0 + 13.0 / 256.0, true),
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
    fn preset_restore_leaves_listening_controls_and_new_direct_routes_unchanged() {
        let emit = |_| {};
        let mut conn = Conn::connect(Box::new(crate::demo::DemoDevice::default()), true, &emit).unwrap();
        let excluded = [
            (Ctl::MonitorVolume, Value::Real(-30.0), Value::Real(-50.0)),
            (Ctl::OutVolume(4), Value::Real(-20.0), Value::Real(-50.0)),
            (Ctl::Phantom(0), Value::Bool(false), Value::Bool(true)),
            (Ctl::AltSpeakers, Value::Bool(false), Value::Bool(true)),
            (Ctl::MonitorMute, Value::Bool(true), Value::Bool(false)),
            (Ctl::Dim, Value::Bool(true), Value::Bool(false)),
            (Ctl::OutMute(4), Value::Bool(true), Value::Bool(false)),
            (Ctl::Route(0), Value::Int(28), Value::Int(12)),
            (Ctl::Route(5), Value::Int(14), Value::Int(17)),
        ];
        let restored = [
            (Ctl::Gain(0), Value::Real(10.0), Value::Real(20.0)),
            (Ctl::Route(1), Value::Int(12), Value::Int(30)),
            (Ctl::Route(6), Value::Int(28), Value::Int(16)),
        ];
        for (ctl, actual, _) in excluded.into_iter().chain(restored) {
            conn.write(ctl, actual).unwrap();
        }
        let snapshot = excluded.into_iter().chain(restored)
            .map(|(ctl, _, want)| (ctl.param(), ctl.kind().encode(want))).collect();
        assert_eq!(conn.restore_preset(snapshot).unwrap(), (restored.len(), 0));
        for (ctl, _, want) in restored {
            assert_eq!(conn.values[&ctl], ctl.kind().encode(want));
        }
        for (ctl, actual, _) in excluded {
            assert_eq!(conn.values[&ctl], ctl.kind().encode(actual));
        }
    }

    #[test]
    fn saved_levels_cannot_exceed_their_fader_maxima() {
        let mut conn = Conn::connect(Box::new(crate::demo::DemoDevice::default()), true, &|_| {}).unwrap();
        let send = Ctl::Send { mix: 0, input: 0, right: false };
        let master = Ctl::MixMaster(2);
        conn.write(master, Value::Real(-10.0)).unwrap();
        let saved = [send, master].map(|ctl| (ctl.param(), ctl.kind().encode(Value::Real(127.0)))).into();
        assert_eq!(conn.restore(&saved).unwrap(), (2, 0));
        for (ctl, db) in [(send, crate::mixer::FADER_MAX), (master, 0.0)] {
            assert_eq!(conn.dev.get(ctl.param(), 2).unwrap(), ctl.kind().encode(Value::Real(db)));
        }
    }

    #[test]
    fn interrupted_audition_is_restored_only_on_the_original_device_with_writes() {
        let dev = crate::demo::DemoDevice::default();
        let ctl = Ctl::MonitorSource;
        let audition = ctl.kind().encode(Value::Int(32));
        dev.set(ctl.param(), &audition).unwrap();
        let mut conn = Conn::connect(Box::new(dev), true, &|_| {}).unwrap();
        let mut pending = Some(("Other device".into(), 28));
        conn.restore_interrupted_audition(&mut pending).unwrap();
        assert_eq!(conn.values[&ctl], audition);
        assert!(pending.is_some());
        pending = Some((conn.serial.clone(), 28));
        conn.writes = false;
        conn.restore_interrupted_audition(&mut pending).unwrap();
        assert_eq!(conn.values[&ctl], audition);
        assert!(pending.is_some());
        conn.writes = true;
        conn.restore_interrupted_audition(&mut pending).unwrap();
        assert_eq!(conn.values[&ctl], ctl.kind().encode(Value::Int(28)));
        assert!(pending.is_none());
    }

    #[test]
    fn demo_presets_save_list_and_recall_without_changing_listening_controls() {
        let (tx, rx) = channel();
        let command = |action| {
            let (reply, result) = channel();
            tx.send(Cmd::Preset { action, reply }).unwrap();
            result
        };
        let host = state::PresetHost { mixer: "channel-name 0 Voice\n".into(), eq: String::new() };
        let save = |name: &str, host, overwrite| PresetAction::Save { name: name.into(), host, overwrite };
        let apply = || PresetAction::Apply { name: "Voice".into() };
        let set = |ctl, value| tx.send(Cmd::Set(ctl, value)).unwrap();
        let empty = command(PresetAction::List);
        let invalid = command(save("../invalid", state::PresetHost::default(), false));
        set(Ctl::Gain(0), Value::Real(10.0));
        set(Ctl::MonitorMute, Value::Bool(true));
        let saved = command(save(" Voice ", host.clone(), false));
        set(Ctl::Gain(0), Value::Real(30.0));
        set(Ctl::MonitorMute, Value::Bool(false));
        let duplicate = command(save("Voice", state::PresetHost::default(), false));
        let other = command(save("Instruments", state::PresetHost::default(), false));
        let names = command(PresetAction::List);
        let recalled = command(apply());
        set(Ctl::Gain(0), Value::Real(20.0));
        let replaced = command(save("Voice", host.clone(), true));
        set(Ctl::Gain(0), Value::Real(30.0));
        let recalled_replacement = command(apply());
        tx.send(Cmd::Quit).unwrap();

        let listened = RefCell::new(Vec::new());
        let gain = RefCell::new(0.0);
        run(&rx, &|e| match e {
            Event::Value(Ctl::MonitorMute, value) => listened.borrow_mut().push(value.as_bool()),
            Event::Value(Ctl::Gain(0), value) => *gain.borrow_mut() = value.as_f64(),
            _ => {}
        }, true);

        assert_eq!(empty.recv().unwrap().unwrap(), PresetEvent::Listed(vec![]));
        assert!(invalid.recv().unwrap().is_err());
        for result in [saved, other, replaced] {
            assert_eq!(result.recv().unwrap().unwrap(), PresetEvent::Saved);
        }
        assert_eq!(duplicate.recv().unwrap().unwrap(), PresetEvent::OverwriteRequired);
        assert_eq!(names.recv().unwrap().unwrap(), PresetEvent::Listed(vec!["Instruments".into(), "Voice".into()]));
        for result in [recalled, recalled_replacement] {
            assert_eq!(result.recv().unwrap().unwrap(), PresetEvent::Applied { host: host.clone(), applied: 1, remaining: 0 });
        }
        let mute = listened.into_inner();
        assert!(mute.contains(&true));
        assert_eq!(mute.last(), Some(&false));
        assert_eq!(gain.into_inner(), 20.0);
    }

    #[test]
    fn preset_commands_refuse_read_only_apply_before_storage() {
        let emit = |_| {};
        let mut conn = Conn::connect(Box::new(crate::demo::DemoDevice::default()), true, &emit).unwrap();
        conn.demo = false;
        conn.writes = false;
        let result = conn.preset(PresetAction::Apply { name: "../invalid".into() }, &HashMap::new()).unwrap();
        assert!(result.unwrap_err().contains("read-only"));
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
    fn audition_keeps_the_original_source_in_snapshots_and_restores_on_release() {
        let dev = Box::new(crate::demo::DemoDevice::default());
        let mut conn = Conn::connect(dev, true, &|_| {}).unwrap();
        let ctl = Ctl::MonitorSource;
        let original = conn.values[&ctl].clone();
        conn.audition(Some(30)).unwrap();
        conn.audition(Some(32)).unwrap();
        assert_eq!(conn.values[&ctl], [32]);
        assert_eq!(conn.snapshot(false)[&ctl.param()], original);
        conn.audition(None).unwrap();
        assert_eq!(conn.values[&ctl], original);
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
