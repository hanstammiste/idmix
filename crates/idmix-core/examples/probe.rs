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

fn num(s: &str) -> u16 {
    s.strip_prefix("0x")
        .map_or_else(|| s.parse(), |h| u16::from_str_radix(h, 16))
        .unwrap_or_else(|_| panic!("bad number: {s}"))
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let a: Vec<&str> = args.iter().map(String::as_str).collect();
    let dev = Device::open()?;
    match a.as_slice() {
        ["get", unit, ch, cs, rest @ ..] => {
            let p = Param::new(num(unit) as u8, num(ch) as u8, num(cs) as u8);
            let len = rest.first().map_or(4, |l| num(l));
            println!("{p:?} -> {:02x?}", dev.get(p, len)?);
        }
        ["set", unit, ch, cs, bytes @ ..] if !bytes.is_empty() => {
            let p = Param::new(num(unit) as u8, num(ch) as u8, num(cs) as u8);
            let data: Vec<u8> = bytes.iter().map(|b| u8::from_str_radix(b, 16).expect("hex byte")).collect();
            dev.set(p, &data)?;
            println!("{p:?} <- {data:02x?}");
        }
        ["hpf", input, freq] => {
            let a = num(input) as u8;
            if *freq == "off" {
                dev.set(Param::new(1, a, 11), &[0])?;
                println!("HPF off on input {a}");
            } else {
                let f: f64 = freq.parse()?;
                let band = idmix_core::dsp::Band { kind: idmix_core::dsp::FilterType::HighPass2, freq: f, gain_db: 0.0, q: 0.707 };
                dev.set(Param::new(7, a, 6), &idmix_core::dsp::record(&band))?;
                for payload in idmix_core::dsp::hpf_payloads(f) {
                    dev.upload_coeffs(Param::new(7, a, 0x1d), &payload)?;
                }
                dev.set(Param::new(1, a, 11), &[1])?;
                println!("HPF on at {f} Hz on input {a}");
            }
        }
        ["bell", input, slot, rest @ ..] => {
            use idmix_core::dsp::{Band, FilterType, record, user_band_payloads};
            let (a, slot) = (num(input) as u8, num(slot) as u8);
            let (band, bypass) = match rest {
                [f, g, q] => (Band { kind: FilterType::Parametric, freq: f.parse()?, gain_db: g.parse()?, q: q.parse()? }, false),
                _ => (Band { kind: FilterType::Parametric, freq: 1000.0, gain_db: 0.0, q: 1.0 }, true),
            };
            dev.set(Param::new(7, a, slot + 6), &record(&band))?;
            for payload in user_band_payloads(slot, &band, bypass) {
                dev.upload_coeffs(Param::new(7, a, 0x1d), &payload)?;
            }
            println!("slot {slot} on input {a}: {}", if bypass { "bypassed".into() } else { format!("{band:?}") });
        }
        ["apf", input, order, phase, pol] => {
            use idmix_core::dsp::{apf_payloads, apf_record, FilterType};
            let a = num(input) as u8;
            let kind = match *order { "1" => FilterType::AllPass1, "2" => FilterType::AllPass2, _ => FilterType::Bypass };
            let phase: f64 = phase.parse()?;
            dev.set(Param::new(7, a, 7), &apf_record(kind, phase))?;
            for payload in apf_payloads(kind, phase, *pol == "1") {
                dev.upload_coeffs(Param::new(7, a, 0x1d), &payload)?;
            }
            println!("input {a}: {kind:?} phase {phase} polarity {}", if *pol == "1" { "inverted" } else { "normal" });
        }
        ["meters", group, count] => println!("{:?}", dev.meters(num(group), num(count))?),
        ["changes", rest @ ..] => {
            let len = rest.first().map_or(64, |l| num(l));
            println!("{:02x?}", dev.pending_changes(len)?);
        }
        _ => eprintln!("usage: probe get <unit> <ch> <cs> [len] | set <unit> <ch> <cs> <hex>... | meters <group> <count> | changes [len]"),
    }
    Ok(())
}
