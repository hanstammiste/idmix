//! Saved device settings, one file per device serial in `$XDG_CONFIG_HOME/idmix/`.
//!
//! The iD2 forgets USB-made changes at power-off (it boots its stored standalone state),
//! so idmix keeps its own copy and offers to restore it on connect.

use std::collections::HashMap;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use crate::usb::Param;

pub type Snapshot = HashMap<Param, Vec<u8>>;

/// Frontend-owned mixer metadata (names, links, mute/solo) and EQ settings, kept as text.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PresetHost {
    pub mixer: String,
    pub eq: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Preset {
    pub device: Snapshot,
    pub host: PresetHost,
}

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
    text.lines().filter_map(|line| {
        let (p, bytes) = parse_record(line)?;
        if p.unit == 255 {
            if p.cs != 0 || p.ch >= crate::controls::MIC_INPUTS { return None; }
            let freq = i16::from_le_bytes(bytes.as_slice().try_into().ok()?);
            if !(20..=250).contains(&freq) { return None; }
            let band = crate::dsp::Band { kind: crate::dsp::FilterType::HighPass2, freq: f64::from(freq), gain_db: 0.0, q: 0.707 };
            return Some((Param::new(7, p.ch, 6), crate::dsp::record(&band).to_vec()));
        }
        // Legacy snapshots can contain an unset ratio (zero), never a restorable setting.
        valid_ratio(p, &bytes).then_some((p, bytes))
    }).collect()
}

fn parse_record(line: &str) -> Option<(Param, Vec<u8>)> {
    let mut f = line.split_whitespace();
    let p = Param::new(f.next()?.parse().ok()?, f.next()?.parse().ok()?, f.next()?.parse().ok()?);
    let hex = f.next()?;
    if f.next().is_some() { return None; }
    let bytes = (0..hex.len()).step_by(2)
        .map(|i| u8::from_str_radix(hex.get(i..i + 2)?, 16).ok())
        .collect::<Option<_>>()?;
    Some((p, bytes))
}

fn valid_ratio(p: Param, bytes: &[u8]) -> bool {
    p.unit != 7 || p.cs != 3 || p.ch >= crate::controls::INPUTS
        || crate::controls::Ctl::CompRatio(p.ch).kind().decode(bytes).is_some_and(|v| v.as_f64() >= 1.0)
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

/// Validate a display name as a single portable filename component; do not silently
/// turn a bad name into a different preset's name.
pub fn preset_name(name: &str) -> io::Result<&str> {
    let name = name.trim();
    if name.is_empty() || name.len() > 200 || name.starts_with('.') || name.ends_with('.')
        || name.chars().any(|c| c.is_control() || "/\\:*?\"<>|".contains(c))
    {
        return Err(io::Error::new(io::ErrorKind::InvalidInput,
            "Enter a preset name (up to 200 bytes, no leading/trailing dots or filename punctuation: / \\ : * ? \" < > |)."));
    }
    Ok(name)
}

fn preset_path(config: &Path, name: &str) -> io::Result<PathBuf> {
    Ok(config.join("presets").join(format!("{}.preset", preset_name(name)?)))
}

/// List the named presets under the idmix configuration directory.
pub fn list_presets(config: &Path) -> io::Result<Vec<String>> {
    let entries = match fs::read_dir(config.join("presets")) {
        Ok(entries) => entries,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e),
    };
    let mut names = Vec::new();
    for entry in entries {
        let entry = entry?;
        let file = entry.file_name();
        if let Some(name) = file.to_str().and_then(|f| f.strip_suffix(".preset"))
            && preset_name(name).is_ok_and(|clean| clean == name)
            && entry.file_type()?.is_file()
        {
            names.push(name.to_owned());
        }
    }
    names.sort();
    Ok(names)
}

/// Save atomically. An existing preset is kept intact unless overwrite was confirmed.
pub fn save_preset(config: &Path, name: &str, preset: &Preset, overwrite: bool) -> io::Result<()> {
    static NEXT_TEMP: AtomicU64 = AtomicU64::new(0);
    let path = preset_path(config, name)?;
    let dir = config.join("presets");
    fs::create_dir_all(&dir)?;
    let (temp, mut file) = loop {
        let id = NEXT_TEMP.fetch_add(1, Ordering::Relaxed);
        let temp = dir.join(format!(".{}-{id}.tmp", std::process::id()));
        match fs::OpenOptions::new().write(true).create_new(true).open(&temp) {
            Ok(file) => break (temp, file),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e),
        }
    };
    let PresetHost { mixer, eq } = &preset.host;
    let result = (|| {
        writeln!(file, "idmix-preset 1 {} {}", mixer.len(), eq.len())?;
        file.write_all(mixer.as_bytes())?;
        file.write_all(eq.as_bytes())?;
        file.write_all(format(&preset.device).as_bytes())?;
        file.sync_all()?;
        drop(file);
        if overwrite { fs::rename(&temp, path) } else { fs::hard_link(&temp, path) }
    })();
    let _ = fs::remove_file(temp);
    result
}

/// Load a preset, reporting missing, unreadable and malformed files separately.
pub fn load_preset(config: &Path, name: &str) -> io::Result<Preset> {
    let path = preset_path(config, name)?;
    if !fs::symlink_metadata(&path)?.is_file() {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "Not a regular preset file."));
    }
    let text = fs::read_to_string(path)?;
    decode_preset(&text).ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "Invalid or unsupported preset file."))
}

fn decode_preset(text: &str) -> Option<Preset> {
    let (header, data) = text.split_once('\n')?;
    let (mixer_size, eq_size) = header.strip_prefix("idmix-preset 1 ")?.split_once(' ')?;
    let (mixer, data) = data.split_at_checked(mixer_size.parse().ok()?)?;
    let (eq, device) = data.split_at_checked(eq_size.parse().ok()?)?;
    if !device.ends_with('\n') { return None; }
    let mut snapshot = Snapshot::new();
    for line in device.lines().filter(|l| !l.is_empty()) {
        let (p, bytes) = parse_record(line)?;
        if valid_ratio(p, &bytes) && snapshot.insert(p, bytes).is_some() { return None; }
    }
    Some(Preset { device: snapshot, host: PresetHost { mixer: mixer.into(), eq: eq.into() } })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preset_names_reject_traversal_instead_of_aliasing() {
        for name in ["", " ", "..", ".", "../Mix", "Mix/One", "Mix\\One", "C:Mix", "Mix\0", "Mix.", ".Mix", &"é".repeat(101)] {
            assert_eq!(preset_name(name).unwrap_err().kind(), io::ErrorKind::InvalidInput, "{name:?}");
        }
        assert_eq!(preset_name("  Voice – Guitar  ").unwrap(), "Voice – Guitar");
    }

    #[test]
    fn preset_file_round_trips_and_requires_overwrite_confirmation() {
        let dir = std::env::temp_dir().join(format!("idmix-preset-test-{}-{:?}", std::process::id(), std::time::SystemTime::now()));
        fs::create_dir(&dir).unwrap();
        struct Cleanup(PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) { let _ = fs::remove_dir_all(&self.0); }
        }
        let dir = Cleanup(dir);
        assert!(list_presets(&dir.0).unwrap().is_empty());
        let mut preset = Preset {
            device: [(Param::new(2, 4, 0), vec![0x2b])].into(),
            host: PresetHost { mixer: "channel-name 1 Guitar – DI\nsolo 0".into(), eq: "band 0 250.0\n".into() },
        };
        save_preset(&dir.0, "  Session  ", &preset, false).unwrap();
        assert_eq!(list_presets(&dir.0).unwrap(), ["Session"]);
        assert_eq!(load_preset(&dir.0, "Session").unwrap(), preset);
        let old = preset.clone();
        preset.host.mixer.clear();
        assert_eq!(save_preset(&dir.0, "Session", &preset, false).unwrap_err().kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(load_preset(&dir.0, "Session").unwrap(), old);
        save_preset(&dir.0, "Session", &preset, true).unwrap();
        assert_eq!(load_preset(&dir.0, "Session").unwrap(), preset);
        fs::write(preset_path(&dir.0, "Session").unwrap(), "idmix-preset 1 1 0\né").unwrap();
        assert_eq!(load_preset(&dir.0, "Session").unwrap_err().kind(), io::ErrorKind::InvalidData);
    }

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
