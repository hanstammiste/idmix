//! Saved device settings, one file per device serial in `$XDG_CONFIG_HOME/idmix/`.
//!
//! The iD2 forgets USB-made changes at power-off (it boots its stored standalone state),
//! so idmix keeps its own copy and offers to restore it on connect.

use std::collections::HashMap;
use std::fs;
use std::io;
use std::path::PathBuf;

use crate::usb::Param;

pub type Snapshot = HashMap<Param, Vec<u8>>;

/// Host-only mono labels; never encoded as device parameters.
#[derive(Clone, Default, PartialEq, Debug)]
pub struct ChannelNames(pub [String; crate::controls::MIXER_INPUTS as usize]);

impl ChannelNames {
    pub fn to_text(&self) -> String {
        self.0.iter().enumerate().filter(|(_, name)| !name.is_empty())
            .map(|(input, name)| format!("channel-name {input} {name}\n")).collect()
    }

    pub fn read_text(&mut self, text: &str) {
        for line in text.lines() {
            let mut fields = line.splitn(3, ' ');
            if let (Some("channel-name"), Some(input), Some(name)) = (fields.next(), fields.next(), fields.next())
                && let Ok(input) = input.parse::<usize>()
                && let Some(slot) = self.0.get_mut(input)
            {
                *slot = name.trim().to_owned();
            }
        }
    }
}

/// `$XDG_CONFIG_HOME/idmix` (or `~/.config/idmix`).
pub fn config_dir() -> Option<PathBuf> {
    std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
        .map(|c| c.join("idmix"))
}

fn path(serial: &str) -> Option<PathBuf> {
    // Serials are like "00-00-0000-0000"; keep only safe file-name characters.
    let name: String = serial.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-').collect();
    Some(config_dir()?.join(format!("{}.state", if name.is_empty() { "unknown" } else { &name })))
}

/// Text format, one parameter per line: `unit ch cs hexbytes`.
/// Legacy host-only HPF cutoffs (`255 input 0`) are migrated to device parameter records.
fn parse(text: &str) -> Snapshot {
    text.lines()
        .filter_map(|l| {
            let mut f = l.split_whitespace();
            let p = Param::new(f.next()?.parse().ok()?, f.next()?.parse().ok()?, f.next()?.parse().ok()?);
            let hex = f.next()?;
            let bytes: Vec<u8> = (0..hex.len()).step_by(2).map(|i| u8::from_str_radix(hex.get(i..i + 2)?, 16).ok()).collect::<Option<_>>()?;
            if p.unit == 255 {
                if p.cs != 0 || p.ch >= crate::controls::MIC_INPUTS { return None; }
                let freq = i16::from_le_bytes(bytes.as_slice().try_into().ok()?);
                if !(20..=250).contains(&freq) { return None; }
                let band = crate::dsp::Band { kind: crate::dsp::FilterType::HighPass2, freq: f64::from(freq), gain_db: 0.0, q: 0.707 };
                return Some((Param::new(7, p.ch, 6), crate::dsp::record(&band).to_vec()));
            }
            // Legacy snapshots can contain an unset ratio (zero), never a restorable setting.
            if p.unit == 7 && p.cs == 3 && p.ch < crate::controls::INPUTS
                && crate::controls::Ctl::CompRatio(p.ch).kind().decode(&bytes).is_none_or(|v| v.as_f64() < 1.0)
            {
                return None;
            }
            Some((p, bytes))
        })
        .collect()
}

fn format(s: &Snapshot) -> String {
    let mut lines: Vec<String> = s
        .iter()
        .map(|(p, b)| format!("{} {} {} {}", p.unit, p.ch, p.cs, b.iter().map(|x| format!("{x:02x}")).collect::<String>()))
        .collect();
    lines.sort();
    lines.join("\n") + "\n"
}

/// None when nothing was saved for this device yet (or the file is unreadable).
pub fn load(serial: &str) -> Option<Snapshot> {
    fs::read_to_string(path(serial)?).ok().map(|t| parse(&t))
}

pub fn save(serial: &str, s: &Snapshot) -> io::Result<()> {
    let p = path(serial).ok_or_else(|| io::Error::other("no HOME or XDG_CONFIG_HOME"))?;
    fs::create_dir_all(p.parent().expect("state path has a parent"))?;
    // Write then rename, so a crash never leaves a half-written file.
    let tmp = p.with_extension("state.tmp");
    fs::write(&tmp, format(s))?;
    fs::rename(tmp, p)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_channel_names_round_trip_independently() {
        let mut names = ChannelNames::default();
        names.0[0] = "Voice".into();
        names.0[1] = "Guitar – DI".into();
        let mut restored = ChannelNames::default();
        restored.read_text(&names.to_text());
        assert_eq!(restored, names);
        restored.read_text("channel-name 999 invalid\nchannel-name nope invalid\n");
        assert_eq!(restored, names);
    }

    #[test]
    fn unset_compressor_ratios_are_not_restorable() {
        let saved = parse("7 0 3 0000\n7 1 3 0002\n7 2 3 00\n7 3 3 0004\n");
        assert!(!saved.contains_key(&Param::new(7, 0, 3)));
        assert!(!saved.contains_key(&Param::new(7, 2, 3)));
        assert_eq!(saved[&Param::new(7, 1, 3)], [0, 2]);
        assert_eq!(saved[&Param::new(7, 3, 3)], [0, 4]);
    }

    #[test]
    fn hpf_cutoffs_round_trip_per_input() {
        let snap = parse("255 0 0 b400\n255 1 0 4b00\n");
        assert_eq!(crate::dsp::parse_record(&snap[&Param::new(7, 0, 6)]).unwrap().freq, 180.0);
        assert_eq!(crate::dsp::parse_record(&snap[&Param::new(7, 1, 6)]).unwrap().freq, 75.0);
        let text = format(&snap);
        assert!(!text.contains("255 "));
        assert_eq!(parse(&text), snap);
    }

    #[test]
    fn text_round_trip() {
        let s: Snapshot = [(Param::new(5, 10, 1), vec![0x00, 0xfb]), (Param::new(2, 4, 0), vec![0x2b])].into();
        assert_eq!(parse(&format(&s)), s);
        // Garbage lines are skipped instead of failing the whole file.
        assert_eq!(parse("2 4 0 2b\nnonsense\n1 2\n5 1 1 zz\n").len(), 1);
    }
}
