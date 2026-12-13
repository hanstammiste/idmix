//! Input filter mathematics and wire encoding; no device access.

use std::f64::consts::{PI, SQRT_2};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum FilterType {
    LowPass2 = 1,
    HighPass2 = 3,
    LowShelf2 = 5,
    HighShelf2 = 7,
    Parametric = 8,
    Bypass = 11,
    AllPass1 = 12,
    AllPass2 = 13,
    Mute = 14,
}

impl FilterType {
    pub fn id(self) -> u8 {
        self as u8
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Band {
    pub kind: FilterType,
    pub freq: f64,
    pub gain_db: f64,
    pub q: f64,
}

pub const USER_BAND_DEFAULTS: [Band; 4] = [
    Band { kind: FilterType::LowShelf2, freq: 25.0, gain_db: 0.0, q: 0.707 },
    Band { kind: FilterType::Parametric, freq: 500.0, gain_db: 0.0, q: 2.0 },
    Band { kind: FilterType::Parametric, freq: 2000.0, gain_db: 0.0, q: 2.0 },
    Band { kind: FilterType::HighShelf2, freq: 12800.0, gain_db: 0.0, q: 0.707 },
];

const PREAMP_RATES: [u32; 6] = [44100, 48000, 88200, 96000, 176400, 192000];
const BYPASS: [f64; 6] = [1.0, 0.0, 0.0, 0.0, 0.0, 0.0];

fn coefficients(mix: [f64; 3], g: f64, k: f64) -> [f64; 6] {
    let a1 = 1.0 / (1.0 + g * (g + k));
    let a2 = g * a1;
    [mix[0], mix[1], mix[2], a1, a2, g * a2]
}

/// Returns `(m0, m1, m2, a1, a2, a3)` for a linear trapezoidal SVF.
/// Active bands require finite gain, positive Q and `0 < freq < fs / 2`.
/// AllPass1 here uses ordinary frequency Hz, not the vari-phase knob model.
pub fn svf(band: &Band, fs: f64) -> [f64; 6] {
    match band.kind {
        FilterType::Bypass => return BYPASS,
        FilterType::Mute => return [0.0; 6],
        _ => {}
    }
    assert!(fs.is_finite() && band.freq > 0.0 && band.freq < fs / 2.0);
    assert!(band.q.is_finite() && band.q > 0.0 && band.gain_db.is_finite());

    let mut g = (PI * band.freq / fs).tan();
    let mut k = 1.0 / band.q;
    // Andrew Simper, Cytomic: https://cytomic.com/files/dsp/SvfLinearTrapOptimised2.pdf
    // A = 10^(dB/40); shelving g shifts keep the half-gain frequency at band.freq.
    let mix = match band.kind {
        FilterType::LowPass2 => [0.0, 0.0, 1.0],
        FilterType::HighPass2 => [1.0, -k, -1.0],
        FilterType::LowShelf2 => {
            let a = 10.0_f64.powf(band.gain_db / 40.0);
            g /= a.sqrt();
            [1.0, k * (a - 1.0), a * a - 1.0]
        }
        FilterType::HighShelf2 => {
            let a = 10.0_f64.powf(band.gain_db / 40.0);
            g *= a.sqrt();
            [a * a, k * (1.0 - a) * a, 1.0 - a * a]
        }
        FilterType::Parametric => {
            let a = 10.0_f64.powf(band.gain_db / 40.0);
            k /= a;
            [1.0, k * (a * a - 1.0), 0.0]
        }
        FilterType::AllPass1 => {
            // With k=2, (s²-1)/(s+1)² cancels to a first-order all-pass.
            k = 2.0;
            [1.0, -2.0, -2.0]
        }
        FilterType::AllPass2 => [1.0, -2.0 * k, 0.0],
        FilterType::Bypass | FilterType::Mute => unreachable!(),
    };
    coefficients(mix, g, k)
}

/// Encodes the parameter record, independently of coefficient uploads.
/// Frequency is truncated to integer Hz; gain and Q round half away from zero.
pub fn record(band: &Band) -> [u8; 8] {
    let mut bytes = [0; 8];
    bytes[0] = band.kind.id();
    bytes[2..4].copy_from_slice(&(band.freq as u16).to_le_bytes());
    bytes[4..6].copy_from_slice(&((band.gain_db * 256.0).round() as i16).to_le_bytes());
    bytes[6..8].copy_from_slice(&((band.q * 256.0).round() as u16).to_le_bytes());
    bytes
}

/// Decodes a parameter record. Unknown types, unused slots and invalid active filters are ignored.
pub fn parse_record(bytes: &[u8]) -> Option<Band> {
    let bytes: &[u8; 8] = bytes.try_into().ok()?;
    let kind = match u16::from_le_bytes([bytes[0], bytes[1]]) {
        1 => FilterType::LowPass2,
        3 => FilterType::HighPass2,
        5 => FilterType::LowShelf2,
        7 => FilterType::HighShelf2,
        8 => FilterType::Parametric,
        11 => FilterType::Bypass,
        12 => FilterType::AllPass1,
        13 => FilterType::AllPass2,
        14 => FilterType::Mute,
        _ => return None,
    };
    let band = Band {
        kind,
        freq: f64::from(u16::from_le_bytes([bytes[2], bytes[3]])),
        gain_db: f64::from(i16::from_le_bytes([bytes[4], bytes[5]])) / 256.0,
        q: f64::from(u16::from_le_bytes([bytes[6], bytes[7]])) / 256.0,
    };
    if !matches!(kind, FilterType::Bypass | FilterType::Mute)
        && (band.freq <= 0.0 || band.freq >= 22050.0 || band.q <= 0.0)
    {
        return None;
    }
    Some(band)
}

/// Reverses the phase record's rounded frequency to the corresponding knob position.
pub fn apf_phase(band: &Band) -> Option<f64> {
    if !matches!(band.kind, FilterType::AllPass1 | FilterType::AllPass2) || band.freq <= 0.0 {
        return None;
    }
    let resistance = apf_frequency(band.kind, 1.0) / band.freq;
    let taper = 1.0 - (resistance - 1000.0) / 100000.0;
    let x = if taper <= 0.85 { taper / 1.7 } else { (taper - 0.85) / 0.3 + 0.5 };
    Some((180.0 * x).clamp(0.0, 180.0))
}

/// Encodes six signed coefficients with 30 fractional bits, saturating before truncation.
/// Only the output mix (first three values) receives the slot-specific scale.
pub fn payload(slot: u8, fs: u32, coeffs: [f64; 6], first_three_scale: f64) -> [u8; 32] {
    let mut bytes = [0; 32];
    bytes[..4].copy_from_slice(&u32::from(slot).to_le_bytes());
    bytes[4..8].copy_from_slice(&fs.to_le_bytes());
    for (i, mut value) in coeffs.into_iter().enumerate() {
        if i < 3 {
            value *= first_three_scale;
        }
        let word = (value * 1073741824.0).clamp(f64::from(i32::MIN), f64::from(i32::MAX)) as i32;
        bytes[8 + 4 * i..12 + 4 * i].copy_from_slice(&word.to_le_bytes());
    }
    bytes
}

/// Generates the six dedicated HPF banks; frequency must be within 20..=250 Hz.
pub fn hpf_payloads(freq: f64) -> Vec<[u8; 32]> {
    assert!((20.0..=250.0).contains(&freq));
    let band = Band { kind: FilterType::HighPass2, freq, gain_db: 0.0, q: 0.707 };
    PREAMP_RATES.into_iter().map(|fs| payload(0, fs, svf(&band, f64::from(fs)), 0.5)).collect()
}

/// Generates the four user-EQ banks. Slots 4..=7 exclude the dedicated HPF/APF.
pub fn user_band_payloads(slot: u8, band: &Band, bypass: bool) -> Vec<[u8; 32]> {
    assert!((4..=7).contains(&slot));
    PREAMP_RATES[..4].iter().map(|&fs| {
        let coeffs = if bypass { BYPASS } else { svf(band, f64::from(fs)) };
        payload(slot, fs, coeffs, 0.5)
    }).collect()
}

/// Generates the six vari-phase banks. The degree-labelled knob is clamped to 0..=180.
/// Polarity also applies when the all-pass is bypassed.
/// Corner frequency of the variable-phase RC network: 1/(2πRC), √2/(2πRC) for second order.
fn apf_frequency(kind: FilterType, resistance: f64) -> f64 {
    match kind {
        FilterType::AllPass2 => SQRT_2 / (2.0 * PI * 44e-9 * resistance),
        _ => 1.0 / (2.0 * PI * 22e-9 * resistance),
    }
}

/// The 8-byte record for the variable-phase slot. Its frequency field is informational: the
/// filter is defined by the coefficients. Q words follow the observed 128 (types 11/12) and 121 (13).
pub fn apf_record(kind: FilterType, phase_deg: f64) -> [u8; 8] {
    let x = (phase_deg / 180.0).clamp(0.0, 1.0);
    let taper = if x <= 0.5 { 1.7 * x } else { 0.3 * (x - 0.5) + 0.85 };
    let resistance = (1.0 - taper) * 100000.0 + 1000.0;
    let freq = apf_frequency(kind, resistance);
    let q_word: u16 = if kind == FilterType::AllPass2 { 121 } else { 128 };
    let f = (freq.round() as u16).clamp(20, 20000).to_le_bytes();
    let q = q_word.to_le_bytes();
    [kind.id(), 0, f[0], f[1], 0, 0, q[0], q[1]]
}

/// Variable-phase (slot 1) coefficients at `fs`, before the iD2's output-mix scaling.
pub fn apf_coeffs(kind: FilterType, phase_deg: f64, polarity_inverted: bool, fs: f64) -> [f64; 6] {
    let x = (phase_deg / 180.0).clamp(0.0, 1.0);
    let taper = if x <= 0.5 { 1.7 * x } else { 0.3 * (x - 0.5) + 0.85 };
    let resistance = (1.0 - taper) * 100000.0 + 1000.0;
    // Tuned to the RC network's corner frequency f = 1/(2*pi*R*C) (as displayed by the
    // vendor app), g = tan(pi*f/fs). Taking the decompiled writer literally (no 2*pi) put the
    // filter above Nyquist near phase 180 and made it unstable on hardware.
    let g = (PI * apf_frequency(kind, resistance) / fs).tan();
    let mut coeffs = match kind {
        FilterType::AllPass1 => coefficients([1.0, -2.0, -2.0], g, 2.0),
        FilterType::AllPass2 => {
            let k = 3.0 / SQRT_2;
            coefficients([1.0, -2.0 * k, 0.0], g, k)
        }
        _ => BYPASS,
    };
    if polarity_inverted {
        for value in &mut coeffs[..3] {
            *value = -*value;
        }
    }
    coeffs
}

pub fn apf_payloads(kind: FilterType, phase_deg: f64, polarity_inverted: bool) -> Vec<[u8; 32]> {
    assert!(matches!(kind, FilterType::Bypass | FilterType::AllPass1 | FilterType::AllPass2));
    assert!(phase_deg.is_finite());
    PREAMP_RATES.into_iter().map(|fs| payload(1, fs, apf_coeffs(kind, phase_deg, polarity_inverted, f64::from(fs)), 0.25)).collect()
}

/// Linear magnitude response of SVF coefficients at `freq` (the digital transfer of the
/// two-state update, using all six coefficients); e.g. for drawing an EQ curve.
pub fn magnitude(c: [f64; 6], freq: f64, fs: f64) -> f64 {
    response(c, freq, fs).0
}

/// Magnitude (linear) and phase (radians) of SVF coefficients at `freq`: H(z) = N(z⁻¹)/D(z⁻¹)
/// evaluated on the unit circle, from the same two-state update as [`magnitude`].
pub fn response(c: [f64; 6], freq: f64, fs: f64) -> (f64, f64) {
    let [m0, m1, m2, a1, a2, a3] = c;
    let (a, b, c, d) = (2.0 * a1 - 1.0, -2.0 * a2, 2.0 * a2, 1.0 - 2.0 * a3);
    let (u, v) = (2.0 * a2, 2.0 * a3);
    let (p, q, r) = (m1 * a1 + m2 * a2, -m1 * a2 + m2 * (1.0 - a3), m0 + m1 * a2 + m2 * a3);
    let trace = a + d;
    let det = a * d - b * c;
    let numerator = [r, -r * trace + p * u + q * v, r * det + p * (b * v - d * u) + q * (c * u - a * v)];
    let w = 2.0 * PI * freq / fs;
    // x + y·e^(−jω) + z·e^(−2jω) as (real, imaginary).
    let eval = |[x, y, z]: [f64; 3]| (x + y * w.cos() + z * (2.0 * w).cos(), -(y * w.sin() + z * (2.0 * w).sin()));
    let (nr, ni) = eval(numerator);
    let (dr, di) = eval([1.0, -trace, det]);
    (nr.hypot(ni) / dr.hypot(di), ni.atan2(nr) - di.atan2(dr))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn word(bytes: &[u8; 32], index: usize) -> i32 {
        i32::from_le_bytes(bytes[index * 4..index * 4 + 4].try_into().unwrap())
    }

    fn close(actual: f64, expected: f64) {
        assert!((actual - expected).abs() < 1e-8, "{actual} != {expected}");
    }


    fn band(kind: FilterType, gain_db: f64) -> Band {
        Band { kind, freq: 2000.0, gain_db, q: 0.707 }
    }

    #[test]
    fn low_and_high_pass_have_complementary_extremes() {
        let fs = 48000.0;
        let lp = svf(&band(FilterType::LowPass2, 0.0), fs);
        let hp = svf(&band(FilterType::HighPass2, 0.0), fs);
        close(magnitude(lp, 0.0, fs), 1.0);
        close(magnitude(lp, fs / 2.0, fs), 0.0);
        close(magnitude(hp, 0.0, fs), 0.0);
        close(magnitude(hp, fs / 2.0, fs), 1.0);
        close(magnitude(lp, 2000.0, fs), 0.707);
        close(magnitude(hp, 2000.0, fs), 0.707);
    }

    #[test]
    fn bell_and_shelves_reach_requested_boost_and_cut() {
        let fs = 48000.0;
        for db in [-12.0, 0.0, 12.0] {
            let gain = 10.0_f64.powf(db / 20.0);
            let bell = svf(&band(FilterType::Parametric, db), fs);
            close(magnitude(bell, 2000.0, fs), gain);
            close(magnitude(bell, 0.0, fs), 1.0);
            close(magnitude(bell, fs / 2.0, fs), 1.0);
            for (kind, dc, nyquist) in [(FilterType::LowShelf2, gain, 1.0), (FilterType::HighShelf2, 1.0, gain)] {
                let c = svf(&band(kind, db), fs);
                close(magnitude(c, 0.0, fs), dc);
                close(magnitude(c, fs / 2.0, fs), nyquist);
                close(magnitude(c, 2000.0, fs), gain.sqrt());
            }
        }
    }

    #[test]
    fn all_passes_preserve_magnitude() {
        let fs = 48000.0;
        for kind in [FilterType::AllPass1, FilterType::AllPass2] {
            let c = svf(&band(kind, 0.0), fs);
            for freq in [0.0, 100.0, 2000.0, 10000.0, fs / 2.0] {
                close(magnitude(c, freq, fs), 1.0);
            }
        }
    }

    #[test]
    fn records_decode_device_vectors_and_reject_unknown_slots() {
        for bytes in [
            [3, 0, 126, 0, 0, 0, 181, 0],
            [11, 0, 196, 1, 0, 0, 128, 0],
            [3, 0, 70, 0, 128, 254, 141, 0],
            [8, 0, 224, 1, 128, 0, 38, 1],
            [8, 0, 183, 10, 0, 0, 128, 1],
            [7, 0, 197, 41, 0, 0, 181, 0],
        ] {
            assert_eq!(record(&parse_record(&bytes).unwrap()), bytes);
        }
        let band = parse_record(&[3, 0, 70, 0, 128, 254, 141, 0]).unwrap();
        assert_eq!((band.freq, band.gain_db, band.q), (70.0, -1.5, 141.0 / 256.0));
        assert_eq!(parse_record(&[11, 0, 0, 0, 0, 0, 0, 0]).unwrap().kind, FilterType::Bypass);
        for bytes in [[255; 8], [0; 8], [99, 0, 100, 0, 0, 0, 128, 0], [3, 1, 100, 0, 0, 0, 128, 0]] {
            assert!(parse_record(&bytes).is_none());
        }
        assert!(parse_record(&[3; 7]).is_none());
        for kind in [FilterType::AllPass1, FilterType::AllPass2] {
            for phase in [0.0, 45.0, 90.0, 135.0, 180.0] {
                let b = parse_record(&apf_record(kind, phase)).unwrap();
                assert!((apf_phase(&b).unwrap() - phase).abs() <= 1.0);
            }
        }
        assert!(apf_phase(&parse_record(&apf_record(FilterType::Bypass, 90.0)).unwrap()).is_none());
    }

    #[test]
    fn record_encodes_hpf_and_signed_fractional_values() {
        let hpf = Band { kind: FilterType::HighPass2, freq: 100.0, gain_db: 0.0, q: 0.707 };
        assert_eq!(record(&hpf), [3, 0, 100, 0, 0, 0, 181, 0]);
        let b = Band { gain_db: -1.5 / 256.0, q: 128.5 / 256.0, ..hpf };
        assert_eq!(&record(&b)[4..], &[254, 255, 129, 0]);
    }

    #[test]
    fn payload_saturates_truncates_and_scales_only_output_mix() {
        let c = [10.0, -10.0, 1.75 / 1073741824.0, -1.75 / 1073741824.0, 0.5, 1.0];
        let bytes = payload(7, 96000, c, 0.5);
        let words = std::array::from_fn::<_, 8, _>(|i| word(&bytes, i));
        assert_eq!(words, [7, 96000, i32::MAX, i32::MIN, 0, -1, 0x20000000, 0x40000000]);
        assert_eq!(&bytes[4..8], &96000_u32.to_le_bytes());
    }

    #[test]
    fn bypass_and_mute_preserve_their_wire_behaviour() {
        let b = band(FilterType::Mute, 12.0);
        assert_eq!(svf(&b, 48000.0), [0.0; 6]);
        let bypass = user_band_payloads(4, &b, true);
        for (bytes, fs) in bypass.iter().zip(PREAMP_RATES[..4].iter()) {
            assert_eq!(word(bytes, 0), 4);
            assert_eq!(word(bytes, 1), *fs as i32);
            assert_eq!(&bytes[8..12], &[0, 0, 0, 0x20]);
            assert_eq!(&bytes[12..], &[0; 20]);
        }
        assert_eq!(bypass.len(), 4);
        for inverted in [false, true] {
            let banks = apf_payloads(FilterType::Bypass, 90.0, inverted);
            assert_eq!(banks.len(), 6);
            for (bytes, fs) in banks.iter().zip(PREAMP_RATES) {
                assert_eq!(word(bytes, 0), 1);
                assert_eq!(word(bytes, 1), fs as i32);
                assert_eq!(word(bytes, 2), if inverted { -0x10000000 } else { 0x10000000 });
                assert_eq!(&bytes[12..], &[0; 20]);
            }
        }
    }

    #[test]
    fn hpf_banks_use_each_sample_rate_and_half_output_mix() {
        let b = Band { kind: FilterType::HighPass2, freq: 180.0, gain_db: 0.0, q: 0.707 };
        let banks = hpf_payloads(b.freq);
        assert_eq!(banks.len(), 6);
        for (bytes, fs) in banks.iter().zip(PREAMP_RATES) {
            assert_eq!(*bytes, payload(0, fs, svf(&b, f64::from(fs)), 0.5));
            assert_eq!(word(bytes, 2), 0x20000000);
        }
    }

    #[test]
    fn all_pass_phase_runs_through_minus_180_at_its_corner() {
        // A second-order all-pass is −180° at its centre frequency, ~0° far below, ~−360° far above.
        let band = Band { kind: FilterType::AllPass2, freq: 1000.0, gain_db: 0.0, q: 0.707 };
        let c = svf(&band, 48000.0);
        let deg = |f: f64| {
            let p = response(c, f, 48000.0).1.to_degrees();
            (p + 360.0).rem_euclid(360.0) - 360.0
        };
        assert!((deg(1000.0) + 180.0).abs() < 1.0, "{}", deg(1000.0));
        assert!(deg(20.0) > -20.0 || deg(20.0) < -340.0, "{}", deg(20.0));
    }

    #[test]
    fn vari_phase_is_stable_and_all_pass_at_every_rate() {
        // Regression: at phase 180 the filter was tuned above Nyquist and blew up on hardware.
        for kind in [FilterType::AllPass1, FilterType::AllPass2] {
            for phase in (0..=180).step_by(10) {
                for (bytes, fs) in apf_payloads(kind, f64::from(phase), false).iter().zip(PREAMP_RATES) {
                    let a = [5, 6, 7].map(|i| f64::from(word(bytes, i)) / 1073741824.0);
                    let g = a[1] / a[0];
                    assert!(g > 0.0 && g.is_finite(), "{kind:?} phase {phase} at {fs} Hz: g = {g}");
                    let m = [2, 3, 4].map(|i| f64::from(word(bytes, i)) / 1073741824.0 * 4.0);
                    let c = [m[0], m[1], m[2], a[0], a[1], a[2]];
                    for f in [50.0, 1000.0, 15000.0] {
                        let mag = magnitude(c, f, f64::from(fs));
                        assert!((mag - 1.0).abs() < 1e-3, "{kind:?} phase {phase} at {fs} Hz, {f} Hz: |H| = {mag}");
                    }
                }
            }
        }
    }

    #[test]
    fn vari_phase_uses_resistance_model_and_only_inverts_mix() {
        for kind in [FilterType::AllPass1, FilterType::AllPass2] {
            for (phase, resistance) in [(0.0, 101000.0), (90.0, 16000.0), (180.0, 1000.0)] {
                let normal = apf_payloads(kind, phase, false);
                let inverted = apf_payloads(kind, phase, true);
                for ((bytes, negative), fs) in normal.iter().zip(inverted.iter()).zip(PREAMP_RATES) {
                    let (damping, capacitance, factor) = if kind == FilterType::AllPass1 { (2.0, 22e-9, 1.0) } else { (3.0 / SQRT_2, 44e-9, SQRT_2) };
                    let g = (PI * factor / (2.0 * PI * capacitance * resistance * f64::from(fs))).tan();
                    let a1 = 1.0 / (1.0 + (damping + g) * g);
                    // Independent fixed-point checks include the final g² term and all rate banks.
                    for (i, value) in [a1, g * a1, g * g * a1].into_iter().enumerate() {
                        let expected = (value * 1073741824.0).clamp(f64::from(i32::MIN), f64::from(i32::MAX)) as i32;
                        assert!((i64::from(word(bytes, i + 5)) - i64::from(expected)).abs() <= 1);
                    }
                    assert_eq!(&bytes[20..], &negative[20..]);
                    for i in 2..5 {
                        assert_eq!(word(bytes, i), -word(negative, i));
                    }
                }
            }
            assert_eq!(apf_payloads(kind, -1.0, false), apf_payloads(kind, 0.0, false));
            assert_eq!(apf_payloads(kind, 181.0, false), apf_payloads(kind, 180.0, false));
            assert_ne!(apf_payloads(kind, 0.0, false), apf_payloads(kind, 90.0, false));
        }
    }
}
