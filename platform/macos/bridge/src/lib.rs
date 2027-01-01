use std::collections::HashMap;
use std::sync::{Mutex, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use idmix_core::controls::{self, Ctl, Kind, Value};
use idmix_core::dsp::{self, Band, FilterType};
use idmix_core::eq::EqState;
use idmix_core::mixer::{self, MixerState};
use idmix_core::session::{self, Cmd, Event, PresetAction, PresetEvent, SyncChoice};
use idmix_core::state::PresetHost;
use serde::{Deserialize, Serialize};
use serde_json::{Value as Json, json};

mod analysis;

type Callback = extern "C" fn(*const u8, usize);
type Result<T, E = String> = std::result::Result<T, E>;
type Reply = Result<PresetEvent>;

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum Command {
    Demo,
    Metering { enabled: bool, #[serde(default)] history: bool },
    Set { control: String, value: Json },
    Loopback { source: i32 },
    LoopbackVirtual { source: i32 },
    Sync { choice: Choice },
    Mixer { mix: usize, input: usize, #[serde(flatten)] edit: Edit },
    Link { pair: usize, enabled: bool },
    Rename { pair: usize, input: Option<usize>, name: String },
    Audition { source: Option<i32> },
    Eq { input: usize, #[serde(flatten)] edit: EqEdit },
    Phase { input: usize, enabled: bool, second_order: bool, degrees: f64, polarity: bool },
    PresetList,
    PresetSave { name: String, #[serde(default)] overwrite: bool },
    PresetApply { name: String },
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Choice { FromDevice, ToDevice, Skip }

impl From<Choice> for SyncChoice {
    fn from(choice: Choice) -> Self {
        match choice {
            Choice::FromDevice => Self::FromDevice,
            Choice::ToDevice => Self::ToDevice,
            Choice::Skip => Self::Skip,
        }
    }
}

#[derive(Deserialize)]
#[serde(tag = "edit", content = "value", rename_all = "snake_case")]
enum Edit { Level(f64), Pan(f64), Mute(bool), Solo(bool) }

#[derive(Deserialize)]
#[serde(tag = "edit", rename_all = "snake_case")]
enum EqEdit {
    On { enabled: bool },
    Band { band: usize, kind: u8, freq: f64, gain_db: f64, q: f64, enabled: bool },
    Reset { band: usize },
}

enum Input {
    Event(Event),
    Command(Command),
    Error(String),
    PresetReply { connection: u64, name: Option<String>, result: Reply },
    Stop,
}

struct Worker(mpsc::Sender<Input>, thread::JoinHandle<()>);
static WORKER: Mutex<Option<Worker>> = Mutex::new(None);

#[unsafe(no_mangle)]
pub extern "C" fn idmix_start(demo: bool, event: Option<Callback>) -> bool {
    let (Some(event), Ok(mut worker)) = (event, WORKER.lock()) else { return false };
    if worker.is_some() { return false; }
    let (tx, rx) = mpsc::channel();
    let input_tx = tx.clone();
    let Ok(handle) = thread::Builder::new().name("idmix-native".into()).spawn(move || run(demo, event, input_tx, rx)) else { return false };
    *worker = Some(Worker(tx, handle));
    true
}

/// # Safety
/// `bytes` points to `length` readable bytes for the duration of this call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn idmix_send(bytes: *const u8, length: usize) -> bool {
    if bytes.is_null() || length > 65_536 { return false; }
    let input = match serde_json::from_slice(unsafe { std::slice::from_raw_parts(bytes, length) }) {
        Ok(cmd) => Input::Command(cmd),
        Err(e) => Input::Error(format!("Invalid command: {e}")),
    };
    WORKER.lock().ok().as_deref().and_then(Option::as_ref).is_some_and(|w| w.0.send(input).is_ok())
}

#[unsafe(no_mangle)]
pub extern "C" fn idmix_stop() {
    let Ok(mut worker) = WORKER.lock() else { return };
    if let Some(Worker(tx, handle)) = worker.take() {
        let _ = tx.send(Input::Stop);
        let _ = handle.join();
    }
}

fn emit(callback: Callback, value: &impl Serialize) {
    if let Ok(mut line) = serde_json::to_string(value) {
        line.push('\n');
        callback(line.as_ptr(), line.len());
    }
}

fn run(demo: bool, callback: Callback, tx: mpsc::Sender<Input>, rx: mpsc::Receiver<Input>) {
    let event_tx = tx.clone();
    let (device, handle) = session::spawn(demo, move |event| { let _ = event_tx.send(Input::Event(event)); });
    let mut host = Host::new(callback, tx, device);
    let mut next_save = Instant::now() + Duration::from_secs(1);
    loop {
        match rx.recv_timeout(Duration::from_millis(100)) {
            Ok(Input::Event(event)) => host.event(event),
            Ok(Input::Command(command)) => {
                if let Err(message) = host.command(command) { host.error(message); }
            }
            Ok(Input::Error(message)) => host.error(message),
            Ok(Input::PresetReply { connection, name, result }) => {
                if connection == host.connection {
                    host.preset_pending = false;
                    host.preset_result(name, result);
                }
            }
            Ok(Input::Stop) | Err(mpsc::RecvTimeoutError::Disconnected) => break,
            Err(mpsc::RecvTimeoutError::Timeout) => {}
        }
        host.eq.save_if_due();
        if Instant::now() >= next_save {
            host.mixer.save_if_dirty();
            next_save = Instant::now() + Duration::from_secs(1);
        }
    }
    host.mixer.prepare_quit();
    host.eq.flush();
    host.send(Cmd::Quit);
    let _ = handle.join();
}

#[derive(PartialEq, Serialize)]
struct Meters {
    #[serde(rename = "type")]
    kind: &'static str,
    inputs: [f64; controls::METER_INPUTS.1 as usize],
    mixes: [f64; controls::METER_MIXES.1 as usize],
    outputs: [f64; controls::METER_OUTPUTS.1 as usize],
}

struct Host {
    callback: Callback,
    tx: mpsc::Sender<Input>,
    device: mpsc::Sender<Cmd>,
    mixer: MixerState,
    eq: EqState,
    controls: HashMap<String, Ctl>,
    values: HashMap<Ctl, Value>,
    pending_processing: HashMap<Ctl, Value>,
    meters: Option<Meters>,
    metering: bool,
    meter_history: bool,
    ready: bool,
    awaiting_sync: bool,
    demo: bool,
    persist: bool,
    writes: bool,
    serial: String,
    connection: u64,
    preset_pending: bool,
}

impl Host {
    fn new(callback: Callback, tx: mpsc::Sender<Input>, device: mpsc::Sender<Cmd>) -> Self {
        Self {
            mixer: MixerState::new(device.clone()), eq: EqState::new(device.clone()),
            controls: Ctl::all().into_iter().map(|ctl| (format!("{ctl:?}"), ctl)).collect(),
            callback, tx, device, values: HashMap::new(), pending_processing: HashMap::new(), meters: None,
            metering: true, meter_history: false,
            ready: false, awaiting_sync: false, demo: false, persist: false, writes: false, serial: String::new(),
            connection: 0, preset_pending: false,
        }
    }

    fn send(&self, cmd: Cmd) { let _ = self.device.send(cmd); }
    fn emit(&self, value: Json) { emit(self.callback, &value); }
    fn error(&self, message: String) { self.emit(json!({"type":"error", "message":message})); }

    fn event(&mut self, event: Event) {
        match event {
            Event::Connected { serial, firmware, demo } => {
                self.connection += 1;
                self.preset_pending = false;
                self.mixer = MixerState::new(self.device.clone());
                self.eq = EqState::new(self.device.clone());
                self.values.clear();
                self.pending_processing.clear();
                self.meters = None;
                self.ready = false;
                self.awaiting_sync = false;
                self.demo = demo;
                self.persist = !demo;
                self.writes = demo || session::writes_enabled();
                self.eq.set_writable(self.writes);
                if demo { self.eq.load_demo(); } else { self.eq.attach(&serial); }
                self.serial = serial;
                self.emit(json!({"type":"connected", "demo":demo, "writes":self.writes, "firmware":firmware,
                    "serial":(!demo).then_some(&self.serial)}));
            }
            Event::Disconnected(message) => {
                self.connection += 1;
                self.preset_pending = false;
                self.ready = false;
                self.awaiting_sync = false;
                self.mixer.detach();
                self.eq.detach();
                self.emit(json!({"type":"disconnected", "message":message}));
            }
            Event::Value(ctl, value) => {
                if self.pending_processing.get(&ctl) == Some(&value) { self.pending_processing.remove(&ctl); }
                if self.values.insert(ctl, value) == Some(value) { return; }
                let mixer_changed = match ctl {
                    Ctl::Send { input, .. } => {
                        let pair = usize::from(input) / 2;
                        let old = self.mixer.linked(pair);
                        let adopted = self.mixer.on_value(ctl, value.as_f64());
                        let linked = self.mixer.linked(pair);
                        if self.ready && (1..=4).contains(&pair) && old != linked { self.eq.restore_link(pair, linked); }
                        adopted
                    }
                    Ctl::MixMaster(_) => self.mixer.on_value(ctl, value.as_f64()),
                    Ctl::Route(6) if matches!(value.as_int(), 12 | 14 | 16) => {
                        self.mixer.remember_loopback_virtual(value.as_int());
                        true
                    }
                    Ctl::OpticalInMode | Ctl::SampleRate => true,
                    _ => false,
                };
                let scalar = match value { Value::Bool(v) => json!(v), Value::Int(v) => json!(v), Value::Real(v) => json!(v) };
                self.emit(json!({"type":"value", "control":format!("{ctl:?}"), "value":scalar, "display":ctl.format_value(value)}));
                if self.ready && mixer_changed { self.emit_mixer(); }
            }
            Event::DspState { input, slot, band } => {
                if self.eq.receive(input, slot, band) { self.emit_eq(); }
            }
            Event::Meters { inputs, mixes, outputs } if self.metering && self.ready => {
                let meters = Meters { kind: "meters", inputs, mixes, outputs };
                if self.meters.as_ref() != Some(&meters) {
                    emit(self.callback, &meters);
                    self.meters = Some(meters);
                } else if self.meter_history {
                    const TICK: &[u8] = b"{\"type\":\"meter_tick\"}\n";
                    (self.callback)(TICK.as_ptr(), TICK.len());
                }
            }
            Event::Meters { .. } => {}
            Event::SyncNeeded { mut differences } => {
                differences.extend(self.eq.differences());
                self.awaiting_sync = true;
                if differences.is_empty() {
                    self.sync(SyncChoice::FromDevice);
                } else {
                    self.emit(json!({"type":"sync_needed", "differences":differences}));
                }
            }
            Event::Ready => {
                self.eq.sync(SyncChoice::FromDevice);
                self.ready(None);
            }
            Event::Synced(message) => self.ready(Some(message)),
            Event::Error(message) => self.error(message),
        }
    }

    fn sync(&mut self, choice: SyncChoice) {
        self.awaiting_sync = false;
        self.persist = choice != SyncChoice::Skip;
        self.send(Cmd::Sync(choice));
        self.eq.sync(choice);
    }

    fn ready(&mut self, message: Option<String>) {
        self.mixer.attach(self.persist.then_some(&self.serial));
        self.restore_links();
        if let Some(value) = self.values.get(&Ctl::Route(6)).map(|v| v.as_int()).filter(|v| matches!(v, 12 | 14 | 16)) {
            self.mixer.remember_loopback_virtual(value);
        }
        self.ready = true;
        self.emit_mixer();
        self.emit_eq();
        self.emit(json!({"type":"ready", "message":message}));
    }

    fn restore_links(&self) {
        for pair in 1..=4 { self.eq.restore_link(pair, self.mixer.linked(pair)); }
    }

    fn emit_mixer(&self) {
        let value = |ctl, default| self.values.get(&ctl).map_or(default, |v| v.as_int());
        let optical = controls::optical_channels(value(Ctl::OpticalInMode, 0), value(Ctl::SampleRate, 48_000));
        let st = self.mixer.state();
        let strips: Vec<_> = (0..mixer::INPUTS).map(|input| {
            let pair = input / 2;
            let mixes: Vec<_> = st.strips.iter().map(|mix| {
                let s = mix[input];
                json!({"level":s.level, "pan":s.pan, "muted":s.muted})
            }).collect();
            json!({"input":input, "name":st.channel_name(input), "pair_name":st.pair_name(pair),
                "linked":st.linked[pair], "present":mixer::pair_present(pair, optical), "solo":st.solo[input], "mixes":mixes})
        }).collect();
        self.emit(json!({"type":"mixer", "strips":strips, "routing":self.mixer.routing(optical),
            "loopback_virtual":self.mixer.loopback_virtual()}));
    }

    fn emit_eq(&self) {
        let bands = self.eq.bands.borrow();
        let inputs: Vec<_> = bands.iter().enumerate().map(|(input, bands)| {
            let bands: Vec<_> = bands.iter().enumerate().map(|(n, b)| {
                let mut band = band_json(*b);
                band["enabled"] = json!(self.eq.enabled[input][n].get());
                band
            }).collect();
            let (degrees, second_order) = self.eq.phase[input].get();
            json!({"input":input, "enabled":self.eq.on[input].get(), "bands":bands,
                "phase":{"enabled":self.eq.phase_on[input].get(), "polarity":self.eq.polarity[input].get(), "degrees":degrees, "second_order":second_order}})
        }).collect();
        self.emit(json!({"type":"eq", "eq_inputs":inputs}));
    }

    fn command(&mut self, cmd: Command) -> Result<()> {
        match cmd {
            Command::Demo => self.send(Cmd::Demo),
            Command::Metering { enabled, history } => {
                if self.meter_history != history {
                    self.meter_history = history;
                    self.meters = None;
                }
                if self.metering != enabled {
                    self.metering = enabled;
                    self.meters = None;
                    self.send(Cmd::Metering(enabled));
                }
            }
            Command::Sync { choice } if self.awaiting_sync => {
                let choice = SyncChoice::from(choice);
                if choice == SyncChoice::ToDevice && !self.writes { return Err("The iD2 is read-only.".into()); }
                self.sync(choice);
            }
            Command::PresetList => self.preset(PresetAction::List, None)?,
            Command::PresetSave { name, overwrite } if self.ready => {
                let host = PresetHost { mixer: self.mixer.to_text(), eq: self.eq.to_text() };
                self.preset(PresetAction::Save { name: name.clone(), host, overwrite }, Some(name))?;
            }
            Command::Audition { source: None } => self.send(Cmd::Audition(None)),
            _ if !self.ready => return Err("The iD2 is not ready.".into()),
            _ if !self.writes => return Err("The iD2 is read-only.".into()),
            Command::Set { control, value } => {
                let ctl = *self.controls.get(&control).ok_or_else(|| format!("Unknown control: {control}"))?;
                if ctl.read_only() { return Err(format!("{control} is read-only.")); }
                if ctl == Ctl::ClockSource && value.as_i64() == Some(1)
                    && !self.values.get(&Ctl::DigitalLock).is_some_and(|v| v.as_bool())
                {
                    return Err("The optical clock requires a locked optical input signal.".into());
                }
                let value = scalar(ctl.kind(), &value)?;
                if let Some((input, peer)) = processing_peer(ctl) {
                    if !matches!(ctl, Ctl::InMute(_)) { self.require_input_dsp()?; }
                    self.set_processing(ctl, value);
                    if input >= controls::MIC_INPUTS && self.mixer.linked(usize::from(input / 2)) {
                        self.set_processing(peer, value);
                    }
                } else {
                    self.send(Cmd::Set(ctl, value));
                }
            }
            Command::Loopback { source: 0 } => self.route_loopback(self.mixer.loopback_virtual()),
            Command::Loopback { source: source @ (30 | 32 | 39) } => self.route_loopback(source),
            Command::LoopbackVirtual { source: source @ (12 | 14 | 16) } => {
                self.mixer.remember_loopback_virtual(source);
                self.emit_mixer();
                if self.values.get(&Ctl::Route(6)).is_some_and(|v| matches!(v.as_int(), 12 | 14 | 16)) {
                    self.route_loopback(source);
                }
            }
            Command::Mixer { mix, input, edit } => self.mix_edit(mix, input, edit)?,
            Command::Link { pair, enabled } if pair < mixer::PAIRS => {
                if self.mixer.linked(pair) != enabled {
                    self.mixer.set_link(pair, enabled);
                    if (1..=4).contains(&pair) {
                        let dsp = self.require_input_dsp().is_ok();
                        if dsp {
                            self.eq.set_link(pair, enabled);
                            self.emit_eq();
                        } else {
                            self.eq.restore_link(pair, enabled);
                        }
                        if enabled {
                            let left = (pair * 2) as u8;
                            for ctl in processing_controls(left) {
                                if (dsp || matches!(ctl, Ctl::InMute(_)))
                                    && let Some(&value) = self.pending_processing.get(&ctl).or_else(|| self.values.get(&ctl))
                                    && let Some((_, peer)) = processing_peer(ctl)
                                {
                                    self.set_processing(peer, value);
                                }
                            }
                        }
                    }
                    self.emit_mixer();
                }
            }
            Command::Rename { pair, input, name } if pair < mixer::PAIRS && input.is_none_or(|i| i / 2 == pair) => {
                self.mixer.rename(pair, input, &name);
                self.emit_mixer();
            }
            Command::Audition { source: Some(source @ (30 | 32)) } => self.send(Cmd::Audition(Some(source))),
            Command::Eq { input, edit } if input < controls::INPUTS.into() => {
                self.require_input_dsp()?;
                self.eq_edit(input, edit)?;
                self.emit_eq();
            }
            Command::Phase { input, enabled, second_order, degrees, polarity } if input < controls::MIC_INPUTS.into() => {
                self.require_input_dsp()?;
                self.eq.phase[input].set((degrees.clamp(0.0, 180.0), second_order));
                self.eq.phase_on[input].set(enabled);
                self.eq.polarity[input].set(polarity);
                self.eq.phase_changed(input);
                self.emit_eq();
            }
            Command::PresetApply { name } => self.preset(PresetAction::Apply { name: name.clone() }, Some(name))?,
            _ => return Err("Command is not valid for this control or connection state.".into()),
        }
        Ok(())
    }

    fn require_input_dsp(&self) -> Result<()> {
        if self.values.get(&Ctl::SampleRate).is_some_and(|v| v.as_int() > 96_000) {
            return Err("Input effects are unavailable above 96 kHz.".into());
        }
        Ok(())
    }

    fn set_processing(&mut self, ctl: Ctl, value: Value) {
        let wire_value = ctl.kind().decode(&ctl.kind().encode(value)).unwrap_or(value);
        if self.values.get(&ctl) != Some(&wire_value) || self.pending_processing.contains_key(&ctl) {
            self.pending_processing.insert(ctl, wire_value);
        }
        self.send(Cmd::Set(ctl, value));
    }

    fn route_loopback(&self, source: i32) {
        for (channel, code) in [(6, source), (7, source + 1)] {
            if self.values.get(&Ctl::Route(channel)) != Some(&Value::Int(code)) {
                self.send(Cmd::Set(Ctl::Route(channel), Value::Int(code)));
            }
        }
    }

    fn mix_edit(&self, mix: usize, input: usize, edit: Edit) -> Result<()> {
        let reverb = mix == mixer::REVERB;
        if mix > mixer::REVERB || input >= mixer::INPUTS || reverb && input >= mixer::REVERB_INPUTS {
            return Err("Mixer strip is out of range.".into());
        }
        let linked = self.mixer.linked(input / 2);
        let pair = [input & !1, input | 1];
        let inputs = if linked { &pair[..] } else { std::slice::from_ref(&input) };
        match edit {
            Edit::Level(db) => self.mixer.set_level(mix, inputs, db.clamp(controls::FLOOR_DB, mixer::FADER_MAX)),
            Edit::Pan(pan) if !reverb && !linked => self.mixer.edit(mix, input, |s| s.pan = pan.clamp(-64.0, 64.0).round()),
            Edit::Mute(mute) if !reverb => {
                for &i in inputs { self.mixer.edit(mix, i, |s| s.muted = mute); }
            }
            Edit::Solo(solo) if mix == mixer::MAIN => self.mixer.set_solo(inputs, solo),
            _ => return Err("This strip does not have that control.".into()),
        }
        self.emit_mixer();
        Ok(())
    }

    fn eq_edit(&self, input: usize, edit: EqEdit) -> Result<()> {
        match edit {
            EqEdit::On { enabled } => self.eq.set_on(input, enabled),
            EqEdit::Band { band, kind, freq, gain_db, q, enabled } if band < 4 => {
                let kind = eq_kind(kind).ok_or("Unknown EQ band type.")?;
                self.eq.bands.borrow_mut()[input][band] = Band {
                    kind, freq: freq.clamp(20.0, 20_000.0), gain_db: gain_db.clamp(-12.0, 12.0), q: q.clamp(0.5, 12.0),
                };
                self.eq.enabled[input][band].set(enabled);
                self.eq.changed(input, band);
            }
            EqEdit::Reset { band } if band < 4 => self.eq.reset(input, band),
            _ => return Err("EQ band is out of range.".into()),
        }
        Ok(())
    }

    fn preset(&mut self, action: PresetAction, name: Option<String>) -> Result<()> {
        if self.demo { return Err("Mixer presets are unavailable in demo mode.".into()); }
        if self.preset_pending { return Err("Another mixer preset operation is in progress.".into()); }
        let (reply, result) = mpsc::channel();
        let tx = self.tx.clone();
        let connection = self.connection;
        thread::Builder::new().name("idmix-preset-reply".into()).spawn(move || {
            let result = result.recv().unwrap_or_else(|_| Err("The iD2 session stopped.".into()));
            let _ = tx.send(Input::PresetReply { connection, name, result });
        }).map_err(|e| e.to_string())?;
        self.preset_pending = true;
        self.send(Cmd::Preset { action, reply });
        Ok(())
    }

    fn preset_result(&self, name: Option<String>, result: Reply) {
        let event = match result {
            Ok(PresetEvent::Listed(names)) => json!({"type":"preset_list", "names":names}),
            Ok(PresetEvent::Saved) => json!({"type":"preset_saved", "name":name}),
            Ok(PresetEvent::OverwriteRequired) => json!({"type":"preset_overwrite", "name":name}),
            Ok(PresetEvent::Applied { host, applied, remaining }) if self.ready => {
                if !host.mixer.is_empty() { self.mixer.adopt_preset(&host.mixer); }
                self.restore_links();
                if !host.eq.is_empty() {
                    self.eq.load_text(&host.eq);
                    self.eq.sync(SyncChoice::ToDevice);
                }
                self.emit_mixer();
                self.emit_eq();
                json!({"type":"preset_applied", "name":name, "applied":applied, "remaining":remaining})
            }
            Ok(PresetEvent::Applied { .. }) => json!({"type":"error", "message":"The iD2 disconnected while opening the preset."}),
            Err(message) => json!({"type":"error", "message":message}),
        };
        self.emit(event);
    }
}

fn scalar(kind: Kind, value: &Json) -> Result<Value> {
    let value = match kind {
        Kind::Bool | Kind::Bit0 => value.as_bool().map(Value::Bool),
        Kind::U8 => value.as_u64().and_then(|v| u8::try_from(v).ok()).map(|v| Value::Int(v.into())),
        Kind::I16 => value.as_i64().and_then(|v| i16::try_from(v).ok()).map(|v| Value::Int(v.into())),
        Kind::I32 => value.as_i64().and_then(|v| i32::try_from(v).ok()).map(Value::Int),
        Kind::Db | Kind::Norm | Kind::U16Div(_) => value.as_f64().map(Value::Real),
    };
    value.ok_or_else(|| "Invalid value for this control.".into())
}

fn processing_controls(a: u8) -> [Ctl; 9] {
    [Ctl::CompAttack(a), Ctl::CompRelease(a), Ctl::CompThreshold(a), Ctl::CompRatio(a),
     Ctl::CompMix(a), Ctl::CompMakeup(a), Ctl::DspOrder(a), Ctl::RecordFx(a), Ctl::InMute(a)]
}

fn processing_peer(ctl: Ctl) -> Option<(u8, Ctl)> {
    macro_rules! peer {
        ($($variant:ident),+) => {
            match ctl {
                $(Ctl::$variant(a) => Some((a, Ctl::$variant(a ^ 1))),)+
                _ => None,
            }
        };
    }
    peer!(CompAttack, CompRelease, CompThreshold, CompRatio, CompMix, CompMakeup, DspOrder, RecordFx, InMute)
}

fn eq_kind(kind: u8) -> Option<FilterType> {
    Some(match kind {
        1 => FilterType::LowPass2,
        3 => FilterType::HighPass2,
        5 => FilterType::LowShelf2,
        7 => FilterType::HighShelf2,
        8 => FilterType::Parametric,
        _ => return None,
    })
}

const GRAPH_FS: f64 = 48_000.0;
const RESPONSE_POINTS: usize = 161;

fn graph_frequency(index: usize) -> f64 {
    20.0 * 1000f64.powf(index as f64 / (RESPONSE_POINTS - 1) as f64)
}

/// # Safety
/// `output` points to a writable array of 161 doubles.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn idmix_eq_response(kind: u8, freq: f64, gain_db: f64, q: f64, output: *mut f64) {
    // Device readback can contain values outside the editor's range.
    let coeffs = eq_kind(kind).filter(|_| freq.is_finite() && gain_db.is_finite() && q.is_finite())
        .map(|kind| dsp::svf(&Band {
            kind, freq: freq.clamp(20.0, 20_000.0), gain_db: gain_db.clamp(-128.0, 128.0), q: q.max(0.001),
        }, GRAPH_FS));
    let samples = unsafe { std::slice::from_raw_parts_mut(output, RESPONSE_POINTS) };
    for (i, sample) in samples.iter_mut().enumerate() {
        *sample = coeffs.map_or(0.0, |c| 20.0 * dsp::magnitude(c, graph_frequency(i), GRAPH_FS).max(1e-8).log10());
    }
}

/// # Safety
/// `output` points to a writable array of 161 doubles.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn idmix_phase_response(enabled: bool, second_order: bool, degrees: f64, polarity: bool, output: *mut f64) {
    let kind = match (enabled, second_order) {
        (false, _) => FilterType::Bypass,
        (true, false) => FilterType::AllPass1,
        (true, true) => FilterType::AllPass2,
    };
    let coeffs = dsp::apf_coeffs(kind, degrees, polarity, GRAPH_FS);
    let samples = unsafe { std::slice::from_raw_parts_mut(output, RESPONSE_POINTS) };
    let mut previous = 0.0;
    for (i, sample) in samples.iter_mut().enumerate() {
        let phase = dsp::response(coeffs, graph_frequency(i), GRAPH_FS).1.to_degrees();
        let delta = phase - previous;
        *sample = if i == 0 { -(-phase).rem_euclid(360.0) } else { previous + (delta + 180.0).rem_euclid(360.0) - 180.0 };
        previous = *sample;
    }
}

fn band_json(b: Band) -> Json {
    json!({"kind":b.kind.id(), "freq":b.freq, "gain_db":b.gain_db, "q":b.q})
}

#[cfg(test)]
mod tests {
    use super::*;

    static EVENTS: Mutex<Option<mpsc::Sender<Json>>> = Mutex::new(None);

    extern "C" fn callback(bytes: *const u8, len: usize) {
        let line = unsafe { std::slice::from_raw_parts(bytes, len) };
        let event = serde_json::from_slice(line).unwrap();
        if let Some(tx) = EVENTS.lock().unwrap().as_ref() { let _ = tx.send(event); }
    }

    fn send(command: Json) {
        let command = command.to_string();
        assert!(unsafe { idmix_send(command.as_ptr(), command.len()) });
    }

    fn next(rx: &mpsc::Receiver<Json>, check: impl Fn(&Json) -> bool) -> Json {
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            let event = rx.recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .expect("waiting for the expected bridge event");
            if check(&event) { return event; }
        }
    }

    fn set_control(control: &str, value: Json) {
        send(json!({"type":"set", "control":control, "value":value}));
    }

    fn expect_value(rx: &mpsc::Receiver<Json>, control: &str, expected: &Json) {
        next(rx, |e| {
            e["control"] == control && match (e["value"].as_f64(), expected.as_f64()) {
                (Some(a), Some(b)) => (a - b).abs() < 0.0001,
                _ => &e["value"] == expected,
            }
        });
    }

    #[test]
    fn graph_helpers_capture_boost_and_polarity() {
        let mut points = [0.0; RESPONSE_POINTS];
        unsafe { idmix_eq_response(8, graph_frequency(80), 6.0, 2.0, points.as_mut_ptr()); }
        assert!((points[80] - 6.0).abs() < 1e-8);
        assert!(points[0].abs() < 0.1);
        unsafe { idmix_phase_response(false, false, 90.0, true, points.as_mut_ptr()); }
        assert!(points.iter().all(|p| (*p + 180.0).abs() < 1e-8));
    }

    #[test]
    fn applied_preset_replaces_names_and_restores_links_and_eq() {
        extern "C" fn ignore_event(_: *const u8, _: usize) {}

        let (device, commands) = mpsc::channel();
        let mut host = Host::new(ignore_event, mpsc::channel().0, device);
        host.ready = true;
        let default_pair_name = host.mixer.state().pair_name(0);
        host.mixer.rename(0, None, "Old pair");
        host.mixer.rename(2, Some(4), "Old channel");
        host.preset_result(Some("Test preset".into()), Ok(PresetEvent::Applied {
            host: PresetHost {
                mixer: "link 1 1\nname 1 New pair\nlink 2 0".into(),
                eq: "band 2 0 8 250 5 2\non 2 1 0 0".into(),
            },
            applied: 0,
            remaining: 0,
        }));

        let mixer = host.mixer.state();
        assert_eq!(mixer.pair_name(0), default_pair_name);
        assert_eq!(mixer.pair_name(1), "New pair");
        assert_ne!(mixer.channel_name(4), "Old channel");
        assert!(!mixer.linked[2]);
        assert_eq!(host.eq.mirror(2), Some(3));
        assert_eq!(host.eq.mirror(4), None);
        assert!(commands.try_iter().any(|cmd| matches!(cmd,
            Cmd::EqBand { input: 2, slot: 4, band, bypass: false }
                if band.freq == 250.0 && band.gain_db == 5.0
        )));
    }

    struct Stop;

    impl Drop for Stop {
        fn drop(&mut self) { idmix_stop(); }
    }

    #[test]
    fn demo_round_trips_console_edits_and_delivers_live_meters() {
        let (tx, rx) = mpsc::channel();
        *EVENTS.lock().unwrap() = Some(tx);
        assert!(idmix_start(true, Some(callback)));
        let _stop = Stop;
        next(&rx, |e| e["type"] == "ready");
        let first = next(&rx, |e| e["type"] == "meters");
        assert_eq!(first["inputs"].as_array().unwrap().len(), 18);
        next(&rx, |e| e["type"] == "meters" && e["inputs"] != first["inputs"]);

        send(json!({"type":"set", "control":"ReferenceLevel", "value":-35}));
        next(&rx, |e| e["control"] == "ReferenceLevel" && e["value"] == -35.0);
        send(json!({"type":"mixer", "mix":0, "input":0, "edit":"level", "value":-17.5}));
        next(&rx, |e| e["type"] == "mixer" && e["strips"][0]["mixes"][0]["level"] == -17.5);
        send(json!({"type":"audition", "source":32}));
        next(&rx, |e| e["control"] == "MonitorSource" && e["value"] == 32);
        send(json!({"type":"audition", "source":null}));
        next(&rx, |e| e["control"] == "MonitorSource" && e["value"] == 28);

        send(json!({"type":"loopback_virtual", "source":16}));
        next(&rx, |e| e["type"] == "mixer" && e["loopback_virtual"] == 16);
        send(json!({"type":"loopback", "source":0}));
        next(&rx, |e| e["control"] == "Route(6)" && e["value"] == 16);
        next(&rx, |e| e["control"] == "Route(7)" && e["value"] == 17);

        send(json!({"type":"set", "control":"ClockSource", "value":1}));
        let error = next(&rx, |e| e["type"] == "error");
        assert!(error["message"].as_str().unwrap().contains("locked optical input"));

        for (control, value) in [("SgCountdown", json!(0)), ("SgDuration", json!(250)), ("Gain(0)", json!(18)),
                                 ("SgArmed(0)", json!(true)), ("SgTrigger", json!(1))] {
            send(json!({"type":"set", "control":control, "value":value}));
        }
        next(&rx, |e| e["control"] == "SgStatus" && e["value"] == 1);
        next(&rx, |e| e["control"] == "SgResult(0)" && e["value"] == 1);
        next(&rx, |e| e["control"] == "SgStatus" && e["value"] == 2);
        send(json!({"type":"set", "control":"SgTrigger", "value":2}));
        next(&rx, |e| e["control"] == "Gain(0)" && e["value"] == 18.0);

        send(json!({"type":"eq", "input":0, "edit":"on", "enabled":true}));
        next(&rx, |e| e["type"] == "eq" && e["eq_inputs"][0]["enabled"] == true);
        send(json!({"type":"phase", "input":0, "enabled":true, "degrees":60, "second_order":false, "polarity":true}));
        next(&rx, |e| e["type"] == "eq" && e["eq_inputs"][0]["phase"] == json!({
            "enabled":true, "degrees":60.0, "second_order":false, "polarity":true
        }));
        for (control, value) in [
            ("Gain(0)", json!(34.0)), ("Trim(0)", json!(5.0)), ("Phantom(0)", json!(true)),
            ("Phantom(0)", json!(false)), ("InMute(0)", json!(true)), ("Impedance(0)", json!(3)),
            ("Hmx(0)", json!(true)), ("Lift(0)", json!(true)), ("Hpf(0)", json!(true)), ("HpfFreq(0)", json!(141)),
        ] {
            set_control(control, value.clone());
            expect_value(&rx, control, &value);
        }

        // Copy the most recent left-side edit even before its device acknowledgment.
        set_control("CompRatio(2)", json!(8.0));
        send(json!({"type":"link", "pair":1, "enabled":true}));
        expect_value(&rx, "CompRatio(3)", &json!(8.0));
        for (field, value) in [
            ("CompAttack", json!(31.0)), ("CompRelease", json!(141.0)), ("CompThreshold", json!(-24.5)),
            ("CompMakeup", json!(4.5)), ("CompMix", json!(0.6)), ("DspOrder", json!(1)), ("RecordFx", json!(true)),
            ("InMute", json!(true)),
        ] {
            set_control(&format!("{field}(2)"), value.clone());
            expect_value(&rx, &format!("{field}(3)"), &value);
        }
        let band = json!({"kind":8, "freq":1200.0, "gain_db":3.5, "q":2.5, "enabled":false});
        let mut edit = band.clone();
        edit["type"] = json!("eq");
        edit["edit"] = json!("band");
        edit["input"] = json!(2);
        edit["band"] = json!(2);
        send(edit);
        next(&rx, |e| e["type"] == "eq" && e["eq_inputs"][3]["bands"][2] == band);
        send(json!({"type":"eq", "input":2, "edit":"on", "enabled":true}));
        next(&rx, |e| e["type"] == "eq" && e["eq_inputs"][3]["enabled"] == true);
        send(json!({"type":"eq", "input":2, "edit":"reset", "band":2}));
        next(&rx, |e| e["type"] == "eq" && e["eq_inputs"][3]["bands"][2]["enabled"] == true);

        set_control("SampleRate", json!(176400));
        expect_value(&rx, "SampleRate", &json!(176400));
        for command in [
            json!({"type":"eq", "input":2, "edit":"on", "enabled":false}),
            json!({"type":"set", "control":"CompMix(2)", "value":0}),
        ] {
            send(command);
            assert!(next(&rx, |e| e["type"] == "error")["message"].as_str().unwrap().contains("96 kHz"));
        }
        set_control("InMute(2)", json!(false));
        expect_value(&rx, "InMute(3)", &json!(false));
        send(json!({"type":"preset_list"}));
        let error = next(&rx, |e| e["type"] == "error");
        assert!(error["message"].as_str().unwrap().contains("demo mode"));
    }
}
