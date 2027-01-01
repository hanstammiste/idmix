//! Typed iD2 MK3 controls: wire address, value encoding and the choice tables the UI offers.

use crate::usb::Param;

/// How a control's bytes map to a [`Value`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// u8, nonzero = on.
    Bool,
    /// u8 where only bit 0 is the user-visible state (dim also carries a talkback bit).
    Bit0,
    U8,
    /// i16 signed 8.8 fixed point, dB = raw / 256.
    Db,
    /// i16 normalised: value 0..=1 = raw / 32767.
    Norm,
    /// Plain i16 (e.g. a frequency in Hz).
    I16,
    /// u16 fixed point: value = raw / div (e.g. compressor ms = raw / 6).
    U16Div(u16),
    I32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Value {
    Bool(bool),
    Int(i32),
    /// Any real-valued setting (dB, normalised 0..1, Hz).
    Real(f64),
}

impl Value {
    pub fn as_bool(self) -> bool {
        match self {
            Value::Bool(b) => b,
            Value::Int(i) => i != 0,
            Value::Real(_) => false,
        }
    }
    pub fn as_int(self) -> i32 {
        match self {
            Value::Bool(b) => i32::from(b),
            Value::Int(i) => i,
            Value::Real(d) => d.round() as i32,
        }
    }
    pub fn as_f64(self) -> f64 {
        match self {
            Value::Real(d) => d,
            other => f64::from(other.as_int()),
        }
    }
}

impl Kind {
    pub fn size(self) -> u16 {
        match self {
            Kind::Bool | Kind::Bit0 | Kind::U8 => 1,
            Kind::Db | Kind::Norm | Kind::I16 | Kind::U16Div(_) => 2,
            Kind::I32 => 4,
        }
    }

    /// None when the device returned fewer bytes than the control needs.
    pub fn decode(self, b: &[u8]) -> Option<Value> {
        Some(match self {
            Kind::Bool => Value::Bool(*b.first()? != 0),
            Kind::Bit0 => Value::Bool(b.first()? & 1 != 0),
            Kind::U8 => Value::Int(i32::from(*b.first()?)),
            Kind::Db => Value::Real(f64::from(i16::from_le_bytes(b.get(..2)?.try_into().ok()?)) / 256.0),
            Kind::Norm => Value::Real(f64::from(i16::from_le_bytes(b.get(..2)?.try_into().ok()?)) / 32767.0),
            Kind::I16 => Value::Int(i32::from(i16::from_le_bytes(b.get(..2)?.try_into().ok()?))),
            Kind::U16Div(d) => Value::Real(f64::from(u16::from_le_bytes(b.get(..2)?.try_into().ok()?)) / f64::from(d)),
            Kind::I32 => Value::Int(i32::from_le_bytes(b.get(..4)?.try_into().ok()?)),
        })
    }

    pub fn encode(self, v: Value) -> Vec<u8> {
        match self {
            Kind::Bool | Kind::Bit0 => vec![u8::from(v.as_bool())],
            Kind::U8 => vec![v.as_int().clamp(0, 255) as u8],
            // f64::round rounds half away from zero, matching the official software.
            Kind::Db => ((v.as_f64() * 256.0).round().clamp(-32768.0, 32767.0) as i16).to_le_bytes().to_vec(),
            Kind::Norm => ((v.as_f64().clamp(0.0, 1.0) * 32767.0).round() as i16).to_le_bytes().to_vec(),
            Kind::I16 => (v.as_int().clamp(-32768, 32767) as i16).to_le_bytes().to_vec(),
            Kind::U16Div(d) => ((v.as_f64() * f64::from(d)).round().clamp(0.0, 65535.0) as u16).to_le_bytes().to_vec(),
            Kind::I32 => v.as_int().to_le_bytes().to_vec(),
        }
    }
}

/// Mic inputs on the iD2.
pub const MIC_INPUTS: u8 = 2;
/// All inputs with processing: mic 1-2 (ch 0-1) and optical Dig 1-8 (ch 2-9).
pub const INPUTS: u8 = 10;

/// "Input 1", "Input 2", "Dig 1" … "Dig 8".
pub fn input_name(a: u8) -> String {
    if a < MIC_INPUTS { format!("Input {}", a + 1) } else { format!("Dig {}", a - MIC_INPUTS + 1) }
}
/// Output records: 0..=3 = outputs 1-4 (mono each), 4 = HP1 (stereo, one control).
pub const OUTPUTS: u8 = 5;
/// Routing destinations: 0..=5 physical outputs 1-6, 6/7 = loopback capture inputs 11/12.
pub const ROUTE_DESTS: u8 = 8;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Ctl {
    // System
    SampleRate,
    ClockSource,
    DigitalLock,
    OpticalInMode,
    FrontMeterSource,
    GlobalMute,
    GlobalMuteActive,
    FnAssign,
    // Monitor
    MonitorVolume,
    /// Host feature: restore the saved monitor level when the iD2 connects (the iD2 stores the flag).
    VolumeRecall,
    MonitorMute,
    Dim,
    DimAmount,
    Mono,
    MidSide,
    MonoChannel,
    MonitorSource,
    /// Calibrated monitor level, −128…0 dB. `Reference` engages it.
    ReferenceLevel,
    Reference,
    /// Which speaker pair the monitor feeds: off = Main, on = ALT.
    AltSpeakers,
    // Outputs (index = output record / routing destination)
    OutVolume(u8),
    OutMute(u8),
    Route(u8),
    // Mic inputs
    Gain(u8),
    InMute(u8),
    Phantom(u8),
    Impedance(u8),
    Hmx(u8),
    Lift(u8),
    // Input processing (index = input; idmix shows mic inputs 0-1)
    Trim(u8),
    /// Dedicated high-pass filter on/off, mic inputs 0-1 only.
    Hpf(u8),
    /// Cutoff in Hz, decoded from the dedicated HPF parameter record.
    HpfFreq(u8),
    RecordFx(u8),
    DspOrder(u8),
    CompAttack(u8),
    CompRelease(u8),
    CompThreshold(u8),
    CompRatio(u8),
    /// Wet/dry mix 0..=1; 0 = compressor bypassed.
    CompMix(u8),
    CompMakeup(u8),
    // Smartgain: global settings, run trigger and status; per mic input arm, target, result
    SgDuration,
    SgCountdown,
    SgTrigger,
    SgStatus,
    SgArmed(u8),
    SgTarget(u8),
    SgResult(u8),
    // Talkback
    TalkbackOn,
    TalkbackSource,
    // Comfort Reverb
    ReverbDecay,
    ReverbDamping,
    ReverbBlend,
    // Mixer: send coefficient of `input` into stereo `mix`, left or right side.
    Send { mix: u8, input: u8, right: bool },
    /// Mix master, ch = 2*mix (+1 for right).
    MixMaster(u8),
}

impl Ctl {
    pub fn param(self) -> Param {
        use Ctl::*;
        let p = Param::new;
        match self {
            SampleRate => p(0, 0, 2),
            ClockSource => p(0, 0, 3),
            DigitalLock => p(3, 0, 1),
            OpticalInMode => p(3, 0, 2),
            FrontMeterSource => p(0, 0, 8),
            GlobalMute => p(0, 0, 9),
            GlobalMuteActive => p(0, 0, 10),
            FnAssign => p(4, 0, 13),
            MonitorVolume => p(4, 0, 10),
            VolumeRecall => p(0, 0, 12),
            MonitorMute => p(4, 0, 2),
            Dim => p(4, 0, 3),
            DimAmount => p(4, 0, 4),
            Mono => p(4, 0, 0),
            MidSide => p(4, 0, 1),
            MonoChannel => p(4, 0, 18),
            MonitorSource => p(4, 0, 12),
            ReferenceLevel => p(4, 0, 19),
            Reference => p(4, 0, 20),
            AltSpeakers => p(4, 0, 7),
            OutVolume(o) => p(2, o, 1),
            OutMute(o) => p(2, o, 2),
            Route(d) => p(2, d, 0),
            Gain(a) => p(1, a, 0),
            InMute(a) => p(1, a, 1),
            Hmx(a) => p(1, a, 3),
            Impedance(a) => p(1, a, 4),
            Phantom(a) => p(1, a, 5),
            Lift(a) => p(1, a, 10),
            Trim(a) => p(7, a, 15),
            Hpf(a) => p(1, a, 11),
            HpfFreq(a) => p(7, a, 6),
            RecordFx(a) => p(1, a, 13),
            DspOrder(a) => p(7, a, 5),
            CompAttack(a) => p(7, a, 0),
            CompRelease(a) => p(7, a, 1),
            CompThreshold(a) => p(7, a, 2),
            CompRatio(a) => p(7, a, 3),
            CompMix(a) => p(7, a, 4),
            CompMakeup(a) => p(7, a, 14),
            SgStatus => p(11, 0, 0),
            SgDuration => p(11, 0, 1),
            SgCountdown => p(11, 0, 2),
            SgTrigger => p(11, 0, 4),
            SgResult(a) => p(1, a, 7),
            SgArmed(a) => p(1, a, 8),
            SgTarget(a) => p(1, a, 9),
            TalkbackOn => p(4, 0, 5),
            TalkbackSource => p(4, 0, 6),
            ReverbDecay => p(9, 0, 2),
            ReverbDamping => p(9, 0, 3),
            ReverbBlend => p(9, 0, 4),
            Send { mix, input, right } => p(5, input, 2 * mix + 1 + u8::from(right)),
            MixMaster(c) => p(6, c, 0),
        }
    }

    pub fn kind(self) -> Kind {
        use Ctl::*;
        match self {
            SampleRate | FnAssign => Kind::I32,
            Dim => Kind::Bit0,
            ReverbDecay | ReverbBlend | CompMix(_) => Kind::Norm,
            Trim(_) | CompThreshold(_) | CompMakeup(_) => Kind::Db,
            CompAttack(_) | CompRelease(_) => Kind::U16Div(6),
            CompRatio(_) => Kind::U16Div(256),
            DspOrder(_) | TalkbackSource | SgTrigger | SgStatus | SgResult(_) => Kind::U8,
            SgDuration | SgCountdown => Kind::I32,
            SgTarget(_) => Kind::Db,
            ReverbDamping | HpfFreq(_) => Kind::I16,
            MonitorVolume | DimAmount | ReferenceLevel | OutVolume(_) | Gain(_) | Send { .. } | MixMaster(_) => Kind::Db,
            ClockSource | OpticalInMode | FrontMeterSource | MonoChannel | MonitorSource | Route(_) | Impedance(_) => Kind::U8,
            _ => Kind::Bool,
        }
    }

    /// Device status idmix never writes. Sample rate and clock source are set through
    /// standard UAC clock requests, not these vendor addresses.
    pub fn read_only(self) -> bool {
        matches!(
            self,
            Ctl::DigitalLock | Ctl::GlobalMuteActive | Ctl::SgStatus | Ctl::SgResult(_)
        )
    }

    /// Settings idmix saves and restores. Device status is excluded, and so are the listening
    /// levels (monitor, reference, outputs, headphones) and phantom power: those gate what you hear and
    /// what a microphone receives, so a sync never changes them. Nor the speaker switch.
    pub fn syncable(self) -> bool {
        use Ctl::*;
        !matches!(
            self,
            SampleRate | ClockSource | DigitalLock | GlobalMuteActive | MonitorVolume | OutVolume(_) | Phantom(_) | TalkbackOn
                | AltSpeakers | ReferenceLevel
                | SgTrigger | SgStatus | SgArmed(_) | SgResult(_)
        )
    }

    /// Short human-readable name, for lists of differences.
    pub fn label(self) -> String {
        match self {
            Ctl::Send { mix, input, right } => format!(
                "{}: input {} {} send",
                MIX_NAMES[mix as usize],
                input + 1,
                if right { "right" } else { "left" }
            ),
            Ctl::MixMaster(c) => format!("{} master {}", MIX_NAMES[c as usize / 2], if c % 2 == 0 { "left" } else { "right" }),
            Ctl::Route(d) => match d {
                0..=5 => format!("Output {} source", d + 1),
                _ => format!("Loopback {} source", if d == 6 { "left" } else { "right" }),
            },
            Ctl::OutVolume(o) => format!("{} level", output_name(o)),
            Ctl::OutMute(o) => format!("{} mute", output_name(o)),
            Ctl::Gain(a) => format!("Input {} gain", a + 1),
            Ctl::InMute(a) => format!("Input {} mute", a + 1),
            Ctl::Phantom(a) => format!("Input {} 48V", a + 1),
            Ctl::Impedance(a) => format!("Input {} ORBIT", a + 1),
            Ctl::Hmx(a) => format!("Input {} HMX", a + 1),
            Ctl::Lift(a) => format!("Input {} LIFT", a + 1),
            Ctl::Trim(a) => format!("Input {} preamp trim", a + 1),
            Ctl::Hpf(a) => format!("Input {} high-pass filter", a + 1),
            Ctl::HpfFreq(a) => format!("Input {} high-pass cutoff", a + 1),
            Ctl::RecordFx(a) => format!("{} Record FX", input_name(a)),
            Ctl::DspOrder(a) => format!("{} processing order", input_name(a)),
            Ctl::SgArmed(a) => format!("Input {} Smartgain armed", a + 1),
            Ctl::SgTarget(a) => format!("Input {} Smartgain target", a + 1),
            Ctl::SgResult(a) => format!("Input {} Smartgain result", a + 1),
            Ctl::CompAttack(a) => format!("{} compressor attack", input_name(a)),
            Ctl::CompRelease(a) => format!("{} compressor release", input_name(a)),
            Ctl::CompThreshold(a) => format!("{} compressor threshold", input_name(a)),
            Ctl::CompRatio(a) => format!("{} compressor ratio", input_name(a)),
            Ctl::CompMix(a) => format!("{} compressor mix", input_name(a)),
            Ctl::CompMakeup(a) => format!("{} compressor makeup", input_name(a)),
            other => match other {
                Ctl::SampleRate => "Sample rate",
                Ctl::ClockSource => "Clock source",
                Ctl::DigitalLock => "Optical clock lock",
                Ctl::OpticalInMode => "Optical input mode",
                Ctl::FrontMeterSource => "Front panel meters",
                Ctl::GlobalMute => "Volume knob press mutes",
                Ctl::GlobalMuteActive => "Muted (volume knob)",
                Ctl::FnAssign => "FN button",
                Ctl::MonitorVolume => "Monitor level",
                Ctl::VolumeRecall => "Volume recall",
                Ctl::MonitorMute => "Monitor mute",
                Ctl::Dim => "Dim",
                Ctl::DimAmount => "Dim amount",
                Ctl::Mono => "Mono",
                Ctl::MidSide => "Mid/side",
                Ctl::MonoChannel => "Mono channel",
                Ctl::MonitorSource => "Monitor source",
                Ctl::ReferenceLevel => "Reference level (dB)",
                Ctl::AltSpeakers => "ALT speakers",
                Ctl::SgDuration => "Smartgain duration",
                Ctl::SgCountdown => "Smartgain countdown",
                Ctl::SgTrigger => "Smartgain trigger",
                Ctl::SgStatus => "Smartgain status",
                Ctl::TalkbackOn => "Talkback",
                Ctl::TalkbackSource => "Talkback source",
                Ctl::ReverbDecay => "Reverb decay",
                Ctl::ReverbDamping => "Reverb damping",
                Ctl::ReverbBlend => "Reverb blend",
                _ => "Reference level",
            }
            .to_owned(),
        }
    }

    /// A device or saved value in the units and vocabulary used by the controls.
    pub fn format_value(self, value: Value) -> String {
        use Ctl::*;
        let choices = match self {
            SampleRate => SAMPLE_RATES,
            ClockSource => CLOCK_SOURCES,
            OpticalInMode => OPTICAL_MODES,
            FrontMeterSource => FRONT_METER_SOURCES,
            FnAssign => FN_ASSIGNMENTS,
            MonoChannel => MONO_CHANNELS,
            MonitorSource => MONITOR_SOURCES,
            Route(d) => route_choices(d / 2),
            Impedance(_) => IMPEDANCES,
            DspOrder(_) => DSP_ORDERS,
            SgDuration => SG_DURATIONS,
            SgCountdown => SG_COUNTDOWNS,
            SgTarget(_) => SG_TARGETS,
            TalkbackSource => TALKBACK_SOURCES,
            _ => &[],
        };
        let raw = match self {
            Route(d) => value.as_int() - i32::from(d % 2),
            _ => value.as_int(),
        };
        if let Some((label, _)) = choices.iter().find(|(_, v)| *v == raw) {
            return (*label).to_owned();
        }
        let number = |v: f64| format!("{v:.3}").trim_end_matches('0').trim_end_matches('.').to_owned();
        let v = value.as_f64();
        match self {
            CompRatio(_) => format!("{}:1", number(v)),
            CompAttack(_) | CompRelease(_) => format!("{} ms", number(v)),
            ReverbDamping | HpfFreq(_) => format!("{} Hz", number(v)),
            _ => match self.kind() {
                Kind::Bool | Kind::Bit0 => if value.as_bool() { "on" } else { "off" }.to_owned(),
                Kind::Db => format!("{} dB", number(v)),
                Kind::Norm => format!("{} %", number(v * 100.0)),
                _ => number(v),
            },
        }
    }

    /// Every control the app reads on connect.
    pub fn all() -> Vec<Ctl> {
        use Ctl::*;
        let mut v = vec![
            SampleRate, ClockSource, DigitalLock, OpticalInMode, FrontMeterSource, GlobalMute,
            GlobalMuteActive, FnAssign, MonitorVolume, VolumeRecall, MonitorMute, Dim, DimAmount, Mono, MidSide,
            MonoChannel, MonitorSource, ReferenceLevel, Reference, AltSpeakers, ReverbDecay, ReverbDamping, ReverbBlend, TalkbackOn,
            TalkbackSource, SgDuration, SgCountdown, SgTrigger, SgStatus,
        ];
        v.extend((0..OUTPUTS).flat_map(|o| [OutVolume(o), OutMute(o)]));
        v.extend((0..ROUTE_DESTS).map(Route));
        v.extend((0..MIC_INPUTS).flat_map(|a| {
            [
                Gain(a), Phantom(a), Impedance(a), Hmx(a), Lift(a), Trim(a), Hpf(a), HpfFreq(a), SgArmed(a), SgTarget(a),
                SgResult(a),
            ]
        }));
        // Processing that every input has, optical included.
        v.extend((0..INPUTS).flat_map(|a| {
            [
                InMute(a), RecordFx(a), DspOrder(a), CompAttack(a), CompRelease(a), CompThreshold(a), CompRatio(a), CompMix(a),
                CompMakeup(a),
            ]
        }));
        for mix in 0..MIXES {
            // The reverb send bus (mix 3) has no reverb-return inputs.
            let inputs = if mix == REVERB_MIX { MIXER_INPUTS - 2 } else { MIXER_INPUTS };
            v.extend((0..inputs).flat_map(|input| [false, true].map(|right| Send { mix, input, right })));
        }
        v.extend((0..2 * MIXES).map(MixMaster));
        v
    }
}

fn output_name(o: u8) -> String {
    if o == 4 { "Headphones".into() } else { format!("Output {}", o + 1) }
}

/// Stereo mixes: 0 Main, 1 Mix A, 2 Mix B, 3 reverb send bus.
pub const MIXES: u8 = 4;
pub const MIX_NAMES: [&str; 4] = ["Main Mix", "Mix A", "Mix B", "Reverb Send"];
pub const REVERB_MIX: u8 = 3;
/// Mixer inputs: 0-1 mic, 2-9 optical, 10-15 computer playback, 16-17 reverb return.
pub const MIXER_INPUTS: u8 = 18;
/// Mixer input pairs (input 2q / 2q+1) and their stereo labels.
pub const MIXER_PAIRS: [&str; 9] = [
    "Mic 1 & 2", "Dig 1 & 2", "Dig 3 & 4", "Dig 5 & 6", "Dig 7 & 8",
    "Computer 1 & 2", "Computer 3 & 4", "Computer 5 & 6", "Reverb Return",
];

/// Silence floor of the mixer coefficients.
pub const FLOOR_DB: f64 = -128.0;
/// Pan law constant (slight centre dip on top of a linear crossfade).
const PAN_S: f64 = -0.004_748_821_258_544_922;

/// Linear left/right gain of the pan law for pan `p` in -64 (left) ..= 64 (right).
fn pan_gains(p: f64) -> (f64, f64) {
    let x = 0.5 + p / 128.0;
    ((PAN_S * (1.0 - x) + 1.0 - PAN_S) * (1.0 - x), (PAN_S * x + 1.0 - PAN_S) * x)
}

fn to_db(g: f64) -> f64 {
    if g <= 0.0 { FLOOR_DB } else { (20.0 * g.log10()).max(FLOOR_DB) }
}

/// Left/right send coefficients (dB) for a fader level and pan.
pub fn send_coeffs(level_db: f64, pan: f64) -> (f64, f64) {
    let (l, r) = pan_gains(pan);
    ((level_db + to_db(l)).max(FLOOR_DB), (level_db + to_db(r)).max(FLOOR_DB))
}

/// Fader level and pan recovered from a coefficient pair; `None` level = off (both at the floor).
pub fn send_from_coeffs(l_db: f64, r_db: f64) -> (Option<f64>, f64) {
    match (l_db <= FLOOR_DB, r_db <= FLOOR_DB) {
        (true, true) => return (None, 0.0),
        (false, true) => return (Some(l_db), -64.0),
        (true, false) => return (Some(r_db), 64.0),
        _ => {}
    }
    // The right/left gain ratio grows monotonically with pan: bisect for it.
    let target = r_db - l_db;
    let (mut lo, mut hi) = (-64.0, 64.0);
    for _ in 0..60 {
        let mid = (lo + hi) / 2.0;
        let (l, r) = pan_gains(mid);
        if to_db(r) - to_db(l) < target { lo = mid } else { hi = mid }
    }
    let pan = (lo + hi) / 2.0;
    let (l, r) = pan_gains(pan);
    // Use the louder side; it carries the most precision.
    let level = if l >= r { l_db - to_db(l) } else { r_db - to_db(r) };
    (Some(level), pan)
}

/// A labelled raw value offered in a selector.
pub type Choice = (&'static str, i32);

pub const MONITOR_SOURCES: &[Choice] = &[("Main Mix", 28), ("Mix A", 30), ("Mix B", 32), ("Computer 1+2", 12)];
pub const MONO_CHANNELS: &[Choice] = &[("Left", 1), ("Centre", 0), ("Right", 2)];
pub const OPTICAL_MODES: &[Choice] = &[("ADAT", 0), ("S/PDIF", 1)];

/// Optical input channels that carry audio (iD2 docs, Digital I/O): ADAT carries 8 at 44.1/48 kHz,
/// 4 at 88.2/96 kHz and 2 above; S/PDIF carries 2, and isn't supported at 96 kHz and above.
pub fn optical_channels(mode: i32, rate: i32) -> u8 {
    match (mode, rate) {
        (1, r) if r >= 96_000 => 0,
        (1, _) => 2,
        (_, r) if r > 96_000 => 2,
        (_, r) if r > 48_000 => 4,
        _ => 8,
    }
}
pub const FRONT_METER_SOURCES: &[Choice] = &[("Main", 0), ("Phones", 1)];
/// Compressor ratios offered by Audient's software.
pub const COMP_RATIOS: &[Choice] = &[("2:1", 2), ("4:1", 4), ("8:1", 8), ("16:1", 16)];
/// Default input high-pass cutoff (Hz).
pub const HPF_DEFAULT_HZ: i32 = 100;

/// Smartgain target levels named as in the iD2 documentation (dBFS).
pub const SG_TARGETS: &[Choice] = &[("Safe (−18 dBFS)", -18), ("Standard (−12 dBFS)", -12), ("Impact (−9 dBFS)", -9), ("Hot (−6 dBFS)", -6)];
/// Smartgain measurement duration (ms); the documented choices.
pub const SG_DURATIONS: &[Choice] = &[("3 s", 3000), ("5 s", 5000), ("10 s", 10000), ("20 s", 20000), ("30 s", 30000)];
pub const SG_COUNTDOWNS: &[Choice] =
    &[("Off", 0), ("3 s", 3000), ("5 s", 5000), ("10 s", 10000), ("20 s", 20000), ("30 s", 30000)];
/// Smartgain trigger values: start a run, put the previous gains back, stop.
pub const SG_RUN: i32 = 1;
pub const SG_RESTORE: i32 = 2;
pub const SG_STOP: i32 = 0;
pub const SG_STATUS: [&str; 6] = ["Ready", "Measuring…", "Done", "Failed", "Open", "Closed"];
pub const SG_RESULTS: [&str; 5] = ["–", "Pass", "Timed out", "Too hot", "No signal"];
pub const DSP_ORDERS: &[Choice] = &[("EQ, then compressor", 0), ("Compressor, then EQ", 1)];
/// Talkback source: one of the ten inputs, or none (57 = past the last sample-bus source).
pub const TALKBACK_SOURCES: &[Choice] = &[
    ("None", 57), ("Input 1", 0), ("Input 2", 1), ("Dig 1", 2), ("Dig 2", 3), ("Dig 3", 4),
    ("Dig 4", 5), ("Dig 5", 6), ("Dig 6", 7), ("Dig 7", 8), ("Dig 8", 9),
];
pub const IMPEDANCES: &[Choice] = &[("Punch (2.8 kΩ)", 0), ("Smooth (1.2 kΩ)", 1), ("Vintage (220 Ω)", 3)];
/// Sample rates from the iD2 documentation (Hz).
pub const SAMPLE_RATES: &[Choice] = &[
    ("44.1 kHz", 44100), ("48 kHz", 48000), ("88.2 kHz", 88200), ("96 kHz", 96000), ("176.4 kHz", 176_400), ("192 kHz", 192_000),
];
pub const CLOCK_SOURCES: &[Choice] = &[("Internal", 0), ("Optical (needs a locked signal)", 1)];
pub const FN_ASSIGNMENTS: &[Choice] = &[
    ("Unassigned", 0x00ff_0000),
    ("Mute", 0x0004_0002),
    ("Dim", 0x0004_0003),
    ("Mono", 0x0004_0000),
    ("M/S mode", 0x0004_0001),
    ("Talkback", 0x0004_0005),
    ("Reference level", 0x0004_0014),
    ("Monitor correction", 0x0008_0001),
];

/// Stereo routing choices per output pair, as the left channel's source; right = left + 1.
/// `pair` 0 = outputs 1-2, 1 = outputs 3-4, 2 = HP1 (outputs 5-6), 3 = loopback (inputs 11-12).
pub fn route_choices(pair: u8) -> &'static [Choice] {
    match pair {
        0 => &[("Main", 39), ("ALT", 41), ("Mix A", 30), ("Mix B", 32), ("Virtual Thru 1+2", 12)],
        1 => &[("Main", 39), ("ALT", 41), ("Mix A", 30), ("Mix B", 32), ("Virtual Thru 3+4", 14)],
        2 => &[("Main", 43), ("Mix A", 30), ("Mix B", 32), ("Virtual Thru 1+2 (Host)", 12), ("Virtual Thru 5+6", 16)],
        _ => &[
            ("Main Mix", 39),
            ("Mix A", 30),
            ("Mix B", 32),
            ("Virtual Thru 1+2", 12),
            ("Virtual Thru 3+4", 14),
            ("Virtual Thru 5+6", 16),
        ],
    }
}

/// Meter groups (wValue of the meter request) and how many u16 levels each returns.
pub const METER_INPUTS: (u16, u16) = (0, 18);
pub const METER_MIXES: (u16, u16) = (1, 8);
pub const METER_OUTPUTS: (u16, u16) = (2, 6);

/// Meter word to dBFS: 65535 = 0 dB, floored at -128 dB.
pub fn meter_db(raw: u16) -> f64 {
    if raw == 0 { -128.0 } else { (20.0 * (f64::from(raw) / 65535.0).log10()).max(-128.0) }
}

#[cfg(test)]
mod tests {
    #[test]
    fn values_have_control_units_and_choice_labels() {
        for (ctl, value, expected) in [
            (Ctl::MonitorMute, Value::Bool(true), "on"),
            (Ctl::Hpf(0), Value::Bool(false), "off"),
            (Ctl::CompMix(0), Value::Real(0.42), "42 %"),
            (Ctl::CompThreshold(0), Value::Real(-18.5), "-18.5 dB"),
            (Ctl::Send { mix: 0, input: 10, right: false }, Value::Real(-1.0 / 256.0), "-0.004 dB"),
            (Ctl::HpfFreq(0), Value::Int(180), "180 Hz"),
            (Ctl::CompAttack(0), Value::Real(1.5), "1.5 ms"),
            (Ctl::CompRatio(0), Value::Real(4.0), "4:1"),
            (Ctl::OpticalInMode, Value::Int(1), "S/PDIF"),
            (Ctl::DspOrder(0), Value::Int(1), "Compressor, then EQ"),
            (Ctl::Route(1), Value::Int(13), "Virtual Thru 1+2"),
            (Ctl::SgCountdown, Value::Int(0), "Off"),
        ] {
            assert_eq!(ctl.format_value(value), expected);
        }
    }

    use super::*;

    #[test]
    fn db_round_trip_matches_8_8_fixed_point() {
        assert_eq!(Kind::Db.encode(Value::Real(-20.0)), (-5120i16).to_le_bytes());
        assert_eq!(Kind::Db.encode(Value::Real(-128.0)), [0x00, 0x80]);
        assert_eq!(Kind::Db.encode(Value::Real(-0.5 / 256.0)), (-1i16).to_le_bytes()); // half away from zero
        assert_eq!(Kind::Db.decode(&[0x00, 0xec]), Some(Value::Real(-20.0)));
        assert_eq!(Kind::Db.decode(&[0x00]), None);
    }

    #[test]
    fn reference_value_is_a_separate_fixed_point_register() {
        let ctl = Ctl::ReferenceLevel;
        assert_eq!(ctl.param(), Param::new(4, 0, 19));
        assert_eq!(ctl.kind().decode(&[0x00, 0xec]), Some(Value::Real(-20.0)));
        assert_eq!(ctl.kind().encode(Value::Real(-128.0)), [0x00, 0x80]);
        assert_eq!(ctl.kind().encode(Value::Real(0.0)), [0x00, 0x00]);
    }

    #[test]
    fn headphones_offer_host_playback_1_and_2() {
        let (_, left) = route_choices(2).iter().find(|(label, _)| label.ends_with("(Host)")).unwrap();
        for (dest, source, expected) in [(4, *left, 12), (5, *left + 1, 13)] {
            let ctl = Ctl::Route(dest);
            assert_eq!(ctl.param(), Param::new(2, dest, 0));
            assert_eq!(ctl.kind().encode(Value::Int(source)), [expected]);
        }
    }

    #[test]
    fn reverb_encodings() {
        // Normalised: 0.6 -> round(0.6 * 32767) = 19660, clamped to 0..=1.
        assert_eq!(Kind::Norm.encode(Value::Real(0.6)), 19660i16.to_le_bytes());
        assert_eq!(Kind::Norm.encode(Value::Real(2.0)), 32767i16.to_le_bytes());
        assert_eq!(Kind::Norm.decode(&32767i16.to_le_bytes()), Some(Value::Real(1.0)));
        assert_eq!(Kind::I16.decode(&8000i16.to_le_bytes()), Some(Value::Int(8000)));
    }

    #[test]
    fn optical_channel_counts_follow_mode_and_rate() {
        let adat = [(44_100, 8), (48_000, 8), (88_200, 4), (96_000, 4), (176_400, 2), (192_000, 2)];
        for (rate, n) in adat {
            assert_eq!(optical_channels(0, rate), n, "ADAT at {rate}");
        }
        assert_eq!((optical_channels(1, 48_000), optical_channels(1, 88_200), optical_channels(1, 96_000)), (2, 2, 0));
    }

    #[test]
    fn compressor_encodings() {
        // 10 ms attack = raw 60, 100 ms release = raw 600 (as read from the iD2).
        assert_eq!(Kind::U16Div(6).decode(&[0x3c, 0]), Some(Value::Real(10.0)));
        assert_eq!(Kind::U16Div(6).encode(Value::Real(100.0)), 600u16.to_le_bytes());
        assert_eq!(Kind::U16Div(256).encode(Value::Real(4.0)), 1024u16.to_le_bytes());
    }

    #[test]
    fn dim_only_reports_bit0() {
        assert_eq!(Kind::Bit0.decode(&[0b10]), Some(Value::Bool(false)));
        assert_eq!(Kind::Bit0.decode(&[0b11]), Some(Value::Bool(true)));
    }

    #[test]
    fn addresses_are_unique() {
        let all = Ctl::all();
        let mut params: Vec<_> = all.iter().map(|c| c.param()).collect();
        params.sort_by_key(|p| (p.unit, p.cs, p.ch));
        params.dedup();
        assert_eq!(params.len(), all.len());
    }

    #[test]
    fn meter_scale() {
        assert_eq!(meter_db(65535), 0.0);
        assert!((meter_db(32768) - -6.02).abs() < 0.01);
        assert_eq!(meter_db(0), -128.0);
    }

    #[test]
    fn pan_law_round_trips() {
        for (level, pan) in [(0.0, 0.0), (-5.0, -64.0), (6.0, 64.0), (-20.0, 17.5), (-40.0, -50.0)] {
            let (l, r) = send_coeffs(level, pan);
            let (got, got_pan) = send_from_coeffs(l, r);
            assert!((got.unwrap() - level).abs() < 1e-6, "level {level} pan {pan}: {got:?}");
            assert!((got_pan - pan).abs() < 1e-6, "pan {pan}: {got_pan}");
        }
        // Hard pans put the full level on one side and silence on the other.
        assert_eq!(send_coeffs(-5.0, -64.0), (-5.0, FLOOR_DB));
        assert_eq!(send_from_coeffs(FLOOR_DB, FLOOR_DB), (None, 0.0));
    }
}
