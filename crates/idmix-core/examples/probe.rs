//! Probe: reads parameters / meters / pending changes, and writes single parameters.
//!
//! usage:
//!   probe get <unit> <ch> <cs> [len]
//!   probe set <unit> <ch> <cs> <byte>...   (raw little-endian bytes, hex)
//!   probe meters <group> <count>
//!   probe changes [len]
//!   probe hpf <input 0|1> <freq Hz> | off   (input high-pass filter)
//!   probe bell <input> <slot 4-7> <freq Hz> <gain dB> <q> | off   (one parametric EQ band)
//!   probe apf <input> <off|1|2> <phase 0-180> <polarity 0|1>   (variable phase / polarity)

use idmix_core::usb::{Device, Param};

fn num(s: &str) -> Result<u16, std::num::ParseIntError> {
    s.strip_prefix("0x").map_or_else(|| s.parse(), |h| u16::from_str_radix(h, 16))
}

fn integer(s: &str, min: u8, max: u8) -> Result<u8, Box<dyn std::error::Error>> {
    let n = num(s)?;
    if !(u16::from(min)..=u16::from(max)).contains(&n) {
        return Err(format!("expected {min}..={max}, got {s}").into());
    }
    Ok(n as u8)
}

fn number(s: &str, min: f64, max: f64) -> Result<f64, Box<dyn std::error::Error>> {
    let n = s.parse::<f64>()?;
    if !(min..=max).contains(&n) {
        return Err(format!("expected {min}..={max}, got {s}").into());
    }
    Ok(n)
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let a: Vec<&str> = args.iter().map(String::as_str).collect();
    let dev = Device::open()?;
    match a.as_slice() {
        ["get", unit, ch, cs, rest @ ..] => {
            let p = Param::new(integer(unit, 0, u8::MAX)?, integer(ch, 0, u8::MAX)?, integer(cs, 0, u8::MAX)?);
            let len = rest.first().map(|l| num(l)).transpose()?.unwrap_or(4);
            println!("{p:?} -> {:02x?}", dev.get(p, len)?);
        }
        ["set", unit, ch, cs, bytes @ ..] if !bytes.is_empty() => {
            let p = Param::new(integer(unit, 0, u8::MAX)?, integer(ch, 0, u8::MAX)?, integer(cs, 0, u8::MAX)?);
            let data: Vec<u8> = bytes.iter().map(|b| u8::from_str_radix(b, 16)).collect::<Result<_, _>>()?;
            dev.set(p, &data)?;
            println!("{p:?} <- {data:02x?}");
        }
        ["hpf", input, freq] => {
            let a = integer(input, 0, idmix_core::controls::MIC_INPUTS - 1)?;
            if *freq == "off" {
                dev.set(Param::new(1, a, 11), &[0])?;
                println!("HPF off on input {a}");
            } else {
                let f = number(freq, 20.0, 250.0)?;
                let band = idmix_core::dsp::Band { kind: idmix_core::dsp::FilterType::HighPass2, freq: f, gain_db: 0.0, q: 0.707 };
                let record = idmix_core::dsp::record(&band);
                let payloads = idmix_core::dsp::hpf_payloads(f);
                dev.set(Param::new(7, a, 6), &record)?;
                for payload in payloads {
                    dev.upload_coeffs(Param::new(7, a, 0x1d), &payload)?;
                }
                dev.set(Param::new(1, a, 11), &[1])?;
                println!("HPF on at {f} Hz on input {a}");
            }
        }
        ["bell", input, slot, rest @ ..] => {
            use idmix_core::dsp::{Band, FilterType, record, user_band_payloads};
            let (a, slot) = (integer(input, 0, idmix_core::controls::INPUTS - 1)?, integer(slot, 4, 7)?);
            let (band, bypass) = match rest {
                [f, g, q] => (Band {
                    kind: FilterType::Parametric,
                    freq: number(f, 20.0, 20000.0)?,
                    gain_db: number(g, -128.0, f64::from(i16::MAX) / 256.0)?,
                    q: number(q, 1.0 / 256.0, f64::from(u16::MAX) / 256.0)?,
                }, false),
                ["off"] => (Band { kind: FilterType::Parametric, freq: 1000.0, gain_db: 0.0, q: 1.0 }, true),
                _ => return Err("bell expects <freq> <gain> <q> or off".into()),
            };
            let record = record(&band);
            let payloads = user_band_payloads(slot, &band, bypass);
            dev.set(Param::new(7, a, slot + 6), &record)?;
            for payload in payloads {
                dev.upload_coeffs(Param::new(7, a, 0x1d), &payload)?;
            }
            println!("slot {slot} on input {a}: {}", if bypass { "bypassed".into() } else { format!("{band:?}") });
        }
        ["apf", input, order, phase, pol] => {
            use idmix_core::dsp::{apf_payloads, apf_record, FilterType};
            let a = integer(input, 0, idmix_core::controls::MIC_INPUTS - 1)?;
            let kind = match *order {
                "off" => FilterType::Bypass,
                "1" => FilterType::AllPass1,
                "2" => FilterType::AllPass2,
                _ => return Err("apf order must be off, 1 or 2".into()),
            };
            let phase = number(phase, 0.0, 180.0)?;
            let polarity = integer(pol, 0, 1)? == 1;
            let record = apf_record(kind, phase);
            let payloads = apf_payloads(kind, phase, polarity);
            dev.set(Param::new(7, a, 7), &record)?;
            for payload in payloads {
                dev.upload_coeffs(Param::new(7, a, 0x1d), &payload)?;
            }
            println!("input {a}: {kind:?} phase {phase} polarity {}", if *pol == "1" { "inverted" } else { "normal" });
        }
        ["meters", group, count] => {
            let mut levels = vec![0; usize::from(num(count)?)];
            dev.meters(num(group)?, &mut levels)?;
            println!("{levels:?}");
        }
        ["changes", rest @ ..] => {
            let len = rest.first().map(|l| num(l)).transpose()?.unwrap_or(64);
            println!("{:02x?}", dev.pending_changes(len)?);
        }
        _ => eprintln!("usage: probe get <unit> <ch> <cs> [len] | set <unit> <ch> <cs> <hex>... | meters <group> <count> | changes [len]"),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invalid_filter_arguments_are_rejected_without_truncation_or_nonfinite_values() {
        for input in ["2", "255", "256", "65536", "-1", "bad"] { assert!(integer(input, 0, 1).is_err()); }
        for slot in ["0", "3", "8", "260"] { assert!(integer(slot, 4, 7).is_err()); }
        for pol in ["2", "256"] { assert!(integer(pol, 0, 1).is_err()); }
        for freq in ["NaN", "inf", "-inf", "0", "251", "bad"] { assert!(number(freq, 20.0, 250.0).is_err()); }
        for phase in ["NaN", "-1", "181"] { assert!(number(phase, 0.0, 180.0).is_err()); }
        assert_eq!(integer("0x7", 4, 7).unwrap(), 7);
        assert_eq!(number("250", 20.0, 250.0).unwrap(), 250.0);
    }
}
