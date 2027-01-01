//! In-memory device; no USB, audio-server or saved-state access.

use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::time::{Duration, Instant};

use crate::controls::{Ctl, INPUTS, MIC_INPUTS, MIXER_INPUTS, MIXES, OUTPUTS, Value};
use crate::usb::{Param, Result, Transport};

pub struct DemoDevice {
    state: RefCell<Registers>,
    start: Instant,
}

#[derive(Default)]
struct Registers {
    values: HashMap<Param, Vec<u8>>,
    changes: VecDeque<[u8; 4]>,
    sg_end: Option<Instant>,
    previous_gains: Vec<(u8, Value)>,
}

impl Registers {
    fn value(&self, ctl: Ctl) -> Value {
        self.values.get(&ctl.param()).and_then(|b| ctl.kind().decode(b)).unwrap_or(Value::Int(0))
    }

    fn store(&mut self, p: Param, bytes: Vec<u8>) {
        self.values.insert(p, bytes);
        self.changes.push_back([p.cs, p.ch, 0, p.unit]);
    }

    fn set(&mut self, ctl: Ctl, value: Value) {
        self.store(ctl.param(), ctl.kind().encode(value));
    }

    fn advance(&mut self) {
        if self.sg_end.is_some_and(|end| Instant::now() >= end) {
            self.sg_end = None;
            for a in 0..MIC_INPUTS {
                if self.value(Ctl::SgArmed(a)).as_bool() {
                    self.set(Ctl::Gain(a), Value::Real(42.0));
                    self.set(Ctl::SgResult(a), Value::Int(1));
                    self.set(Ctl::SgArmed(a), Value::Bool(false));
                }
            }
            self.set(Ctl::SgTrigger, Value::Int(0));
            self.set(Ctl::SgStatus, Value::Int(2));
        }
    }
}

impl Default for DemoDevice {
    fn default() -> Self {
        let mut state = Registers::default();
        state.values.insert(Param::new(0, 0, 0), vec![1]);
        let mut serial = vec![0; 32];
        serial[..4].copy_from_slice(b"DEMO");
        state.values.insert(Param::new(0, 0, 1), serial);
        for (ctl, value) in [
            (Ctl::SampleRate, Value::Int(48000)),
            (Ctl::ClockSource, Value::Int(0)),
            (Ctl::MonitorVolume, Value::Real(-30.0)),
            (Ctl::MonitorSource, Value::Int(28)),
            (Ctl::ReferenceLevel, Value::Real(-20.0)),
            (Ctl::Dim, Value::Bool(false)),
            (Ctl::DimAmount, Value::Real(-15.0)),
            (Ctl::VolumeRecall, Value::Bool(true)),
            (Ctl::Gain(0), Value::Real(30.0)),
            (Ctl::Gain(1), Value::Real(0.0)),
            (Ctl::SgDuration, Value::Int(5000)),
            (Ctl::SgCountdown, Value::Int(5000)),
            (Ctl::TalkbackSource, Value::Int(57)),
            (Ctl::ReverbDecay, Value::Real(0.5)),
            (Ctl::ReverbDamping, Value::Int(6000)),
        ] {
            state.set(ctl, value);
        }
        for a in 0..MIC_INPUTS {
            state.set(Ctl::Phantom(a), Value::Bool(false));
            state.set(Ctl::SgTarget(a), Value::Real(-12.0));
        }
        for a in 0..INPUTS {
            for (n, band) in crate::dsp::USER_BAND_DEFAULTS.iter().enumerate() {
                state.values.insert(Param::new(7, a, 10 + n as u8), crate::dsp::record(band).to_vec());
            }
            if a < MIC_INPUTS {
                let hpf = crate::dsp::Band { kind: crate::dsp::FilterType::HighPass2, freq: 100.0, gain_db: 0.0, q: 0.707 };
                state.values.insert(Param::new(7, a, 6), crate::dsp::record(&hpf).to_vec());
                state.values.insert(Param::new(7, a, 7), crate::dsp::apf_record(crate::dsp::FilterType::Bypass, 90.0).to_vec());
            }
            state.set(Ctl::CompAttack(a), Value::Real(10.0));
            state.set(Ctl::CompRelease(a), Value::Real(100.0));
            state.set(Ctl::CompThreshold(a), Value::Real(-18.0));
            state.set(Ctl::CompRatio(a), Value::Real(4.0));
        }
        for o in 0..OUTPUTS {
            state.set(Ctl::OutVolume(o), Value::Real(-20.0));
        }
        for (pair, left) in [39, 41, 43, 39].into_iter().enumerate() {
            for side in 0..2 {
                state.set(Ctl::Route(pair as u8 * 2 + side), Value::Int(left + i32::from(side)));
            }
        }
        for mix in 0..MIXES {
            for input in 0..MIXER_INPUTS {
                for right in [false, true] {
                    let db = match (mix, input, right) {
                        (0, 10, false) | (0, 11, true) => 0.0,
                        (0, 0, _) => -10.0,
                        _ => -128.0,
                    };
                    state.set(Ctl::Send { mix, input, right }, Value::Real(db));
                }
            }
            state.set(Ctl::MixMaster(2 * mix), Value::Real(0.0));
            state.set(Ctl::MixMaster(2 * mix + 1), Value::Real(0.0));
        }
        state.changes.clear();
        Self { state: RefCell::new(state), start: Instant::now() }
    }
}

impl Transport for DemoDevice {
    fn get(&self, p: Param, len: u16) -> Result<Vec<u8>> {
        let mut state = self.state.borrow_mut();
        state.advance();
        Ok(match state.values.get(&p) {
            Some(bytes) => bytes[..bytes.len().min(usize::from(len))].to_vec(),
            None => vec![0; usize::from(len)],
        })
    }

    fn set(&self, p: Param, data: &[u8]) -> Result<()> {
        let mut state = self.state.borrow_mut();
        state.advance();
        state.store(p, data.to_vec());
        // Like the device: Reference is a trigger that copies the reference level and stays off.
        if p == Ctl::Reference.param() && data == [1] {
            let level = state.value(Ctl::ReferenceLevel);
            state.set(Ctl::MonitorVolume, level);
            state.set(Ctl::Reference, Value::Bool(false));
        }
        if p == Ctl::SgTrigger.param() {
            match state.value(Ctl::SgTrigger).as_int() {
                1 => {
                    state.previous_gains = (0..MIC_INPUTS)
                        .filter(|&a| state.value(Ctl::SgArmed(a)).as_bool())
                        .map(|a| (a, state.value(Ctl::Gain(a))))
                        .collect();
                    if state.previous_gains.is_empty() {
                        state.set(Ctl::SgTrigger, Value::Int(0));
                        state.set(Ctl::SgStatus, Value::Int(0));
                    } else {
                        let ms = i64::from(state.value(Ctl::SgDuration).as_int().max(0))
                            + i64::from(state.value(Ctl::SgCountdown).as_int().max(0));
                        state.sg_end = Some(Instant::now() + Duration::from_millis(ms as u64));
                        state.set(Ctl::SgStatus, Value::Int(1));
                    }
                }
                2 => {
                    state.sg_end = None;
                    for (a, value) in std::mem::take(&mut state.previous_gains) {
                        state.set(Ctl::Gain(a), value);
                    }
                    state.set(Ctl::SgTrigger, Value::Int(0));
                    state.set(Ctl::SgStatus, Value::Int(0));
                }
                _ => {
                    state.sg_end = None;
                    state.set(Ctl::SgStatus, Value::Int(0));
                }
            }
        }
        Ok(())
    }

    fn upload_coeffs(&self, _: Param, _: &[u8; 32]) -> Result<()> {
        Ok(())
    }

    fn pending_changes(&self, len: u16) -> Result<Vec<u8>> {
        let mut state = self.state.borrow_mut();
        state.advance();
        let change = state.changes.pop_front().unwrap_or([0xff, 0xff, 0, 0xff]);
        Ok(change[..usize::from(len).min(4)].to_vec())
    }

    fn meters(&self, group: u16, levels: &mut [u16]) -> Result<()> {
        let t = self.start.elapsed().as_secs_f64();
        let amplitude = |db: f64| 10.0_f64.powf(db / 20.0);
        let beat = (t * 2.0).fract();
        let music = -18.0 + 2.0 * (t * 0.7).sin() + 10.0 * (-beat * 12.0).exp();
        let mut inputs = [0.0; MIXER_INPUTS as usize];
        inputs[0] = amplitude(-35.0 + 5.0 * (t * 3.1).sin());
        inputs[10] = amplitude(music);
        inputs[11] = amplitude(music + (t * 1.3).sin());
        let mut state = self.state.borrow_mut();
        state.advance();
        let mut mixes = [0.0; MIXES as usize * 2];
        if group != 0 {
            for (ch, level) in mixes.iter_mut().enumerate() {
                let power: f64 = inputs.iter().enumerate().map(|(input, signal)| {
                    let ctl = Ctl::Send { mix: ch as u8 / 2, input: input as u8, right: ch % 2 != 0 };
                    let db = state.value(ctl).as_f64();
                    if db <= -128.0 { 0.0 } else { (signal * amplitude(db)).powi(2) }
                }).sum();
                *level = power.sqrt() * amplitude(state.value(Ctl::MixMaster(ch as u8)).as_f64());
            }
        }
        for (ch, meter) in levels.iter_mut().enumerate() {
            let level = match group {
                0 => inputs.get(ch).copied().unwrap_or(0.0),
                1 => mixes.get(ch).copied().unwrap_or(0.0),
                2 if ch < 6 => mixes[ch % 2],
                _ => 0.0,
            };
            *meter = (level * f64::from(u16::MAX)).round().clamp(0.0, f64::from(u16::MAX)) as u16;
        }
        Ok(())
    }

    fn serial(&self) -> Option<&str> {
        Some("DEMO")
    }

    fn version(&self) -> u16 {
        0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::controls::{METER_INPUTS, METER_MIXES, METER_OUTPUTS, meter_db};

    fn value(dev: &DemoDevice, ctl: Ctl) -> Value {
        ctl.kind().decode(&dev.get(ctl.param(), ctl.kind().size()).unwrap()).unwrap()
    }

    #[test]
    fn round_trip_echo_and_unset_register() {
        let dev = DemoDevice::default();
        assert_eq!(dev.pending_changes(4).unwrap(), [0xff, 0xff, 0, 0xff]);
        let ctl = Ctl::MonitorVolume;
        dev.set(ctl.param(), &ctl.kind().encode(Value::Real(-42.0))).unwrap();
        assert_eq!(value(&dev, ctl), Value::Real(-42.0));
        assert_eq!(dev.pending_changes(4).unwrap(), [10, 0, 0, 4]);
        assert_eq!(dev.pending_changes(4).unwrap(), [0xff, 0xff, 0, 0xff]);
        assert_eq!(dev.get(Param::new(99, 0, 0), 3).unwrap(), [0; 3]);
    }

    #[test]
    fn defaults_decode_as_intended() {
        let dev = DemoDevice::default();
        for (ctl, want) in [
            (Ctl::SampleRate, Value::Int(48000)), (Ctl::ClockSource, Value::Int(0)),
            (Ctl::MonitorVolume, Value::Real(-30.0)), (Ctl::MonitorSource, Value::Int(28)),
            (Ctl::ReferenceLevel, Value::Real(-20.0)),
            (Ctl::Dim, Value::Bool(false)), (Ctl::DimAmount, Value::Real(-15.0)),
            (Ctl::VolumeRecall, Value::Bool(true)), (Ctl::Gain(0), Value::Real(30.0)),
            (Ctl::Gain(1), Value::Real(0.0)), (Ctl::SgDuration, Value::Int(5000)),
            (Ctl::SgCountdown, Value::Int(5000)),
        ] {
            assert_eq!(value(&dev, ctl), want, "{ctl:?}");
        }
        for a in 0..INPUTS {
            assert_eq!(value(&dev, Ctl::CompAttack(a)), Value::Real(10.0));
            assert_eq!(value(&dev, Ctl::CompRelease(a)), Value::Real(100.0));
        }
        for (dest, want) in [39, 40, 41, 42, 43, 44, 39, 40].into_iter().enumerate() {
            assert_eq!(value(&dev, Ctl::Route(dest as u8)), Value::Int(want));
        }
        for ctl in Ctl::all() {
            assert!(ctl.kind().decode(&dev.get(ctl.param(), ctl.kind().size()).unwrap()).is_some(), "{ctl:?}");
            if let Ctl::Send { mix, input, right } = ctl {
                let want = match (mix, input, right) {
                    (0, 10, false) | (0, 11, true) => 0.0,
                    (0, 0, _) => -10.0,
                    _ => -128.0,
                };
                assert_eq!(value(&dev, ctl), Value::Real(want));
            }
        }
    }

    #[test]
    fn meters_follow_main_sends_not_listening_volume() {
        let dev = DemoDevice::default();
        let mut inputs = [0; METER_INPUTS.1 as usize];
        dev.meters(METER_INPUTS.0, &mut inputs).unwrap();
        for ch in [10, 11] {
            assert!((-21.0..=-5.0).contains(&meter_db(inputs[ch])));
        }
        assert!((-41.0..=-29.0).contains(&meter_db(inputs[0])));
        assert_eq!(inputs[1], 0);
        for input in [0, 10, 11] {
            for right in [false, true] {
                let ctl = Ctl::Send { mix: 0, input, right };
                dev.set(ctl.param(), &ctl.kind().encode(Value::Real(-128.0))).unwrap();
            }
        }
        let mut mixes = [u16::MAX; METER_MIXES.1 as usize];
        let mut outputs = [u16::MAX; METER_OUTPUTS.1 as usize];
        dev.meters(METER_MIXES.0, &mut mixes).unwrap();
        dev.meters(METER_OUTPUTS.0, &mut outputs).unwrap();
        assert_eq!(mixes, [0; METER_MIXES.1 as usize]);
        assert_eq!(outputs, [0; METER_OUTPUTS.1 as usize]);
    }

    #[test]
    fn smartgain_completes_and_restores() {
        let dev = DemoDevice::default();
        for (ctl, v) in [(Ctl::SgArmed(0), Value::Bool(true)), (Ctl::SgTrigger, Value::Int(1))] {
            dev.set(ctl.param(), &ctl.kind().encode(v)).unwrap();
        }
        assert_eq!(value(&dev, Ctl::SgStatus), Value::Int(1));
        dev.state.borrow_mut().sg_end = Some(Instant::now());
        assert_eq!(value(&dev, Ctl::SgStatus), Value::Int(2));
        assert_eq!(value(&dev, Ctl::Gain(0)), Value::Real(42.0));
        assert_eq!(value(&dev, Ctl::Gain(1)), Value::Real(0.0));
        assert_eq!(value(&dev, Ctl::SgResult(0)), Value::Int(1));
        assert_eq!(value(&dev, Ctl::SgArmed(0)), Value::Bool(false));
        assert_eq!(value(&dev, Ctl::SgTrigger), Value::Int(0));
        dev.set(Ctl::SgTrigger.param(), &[2]).unwrap();
        assert_eq!(value(&dev, Ctl::Gain(0)), Value::Real(30.0));
    }
}
