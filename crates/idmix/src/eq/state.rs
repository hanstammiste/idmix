use super::*;
#[cfg(test)]
use super::graph::db_at;
use std::fmt::Write as _;

impl Eq {
    pub fn detach(&self) {
        self.flush();
        self.file.borrow_mut().take();
        self.pending_save.borrow_mut().deadline = None;
    }

    pub fn load_demo(&self) {
        self.detach();
        self.load_text("");
        self.has_saved.set(false);
        self.resolved.set(false);
        *self.device_bands.borrow_mut() = [[None; 4]; INPUTS];
        for phase in &self.device_phase { phase.set(None); }
        self.refresh();
    }

    /// Loads the saved comparison copy without uploading anything.
    pub fn attach(&self, serial: &str) {
        self.detach();
        self.load_text("");
        self.has_saved.set(false);
        self.resolved.set(false);
        *self.device_bands.borrow_mut() = [[None; 4]; INPUTS];
        for phase in &self.device_phase { phase.set(None); }
        let Some(dir) = idmix_core::state::config_dir() else { return };
        let name: String = serial.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-').collect();
        let path = dir.join(format!("{name}.eq"));
        if let Ok(saved) = std::fs::read_to_string(&path) {
            self.load_text(&saved);
            self.has_saved.set(true);
        }
        *self.file.borrow_mut() = Some(path);
        self.refresh();
    }

    pub fn restore_link(&self, pair: usize, on: bool) {
        self.linked[pair].set(on);
    }

    pub fn receive(&self, input: u8, slot: u8, band: Band) {
        let i = usize::from(input);
        match slot {
            4..=7 => self.device_bands.borrow_mut()[i][usize::from(slot - 4)] = Some(band),
            1 if i < MIC => self.device_phase[i].set(Some(band)),
            _ => return,
        }
        if self.resolved.get() {
            self.adopt_device();
            self.save();
        }
    }

    fn device_band(&self, input: usize, n: usize) -> Option<Band> {
        let mut band = self.device_bands.borrow()[input][n]?;
        // Older idmix versions recorded disabled bands as type 11, losing only their shape.
        if band.kind == FilterType::Bypass {
            if band.freq <= 0.0 || band.freq >= 22050.0 || band.q <= 0.0 { return None; }
            band.kind = self.bands.borrow()[input][n].kind;
        }
        Some(band)
    }

    pub fn differences(&self) -> Vec<String> {
        if !self.has_saved.get() { return Vec::new(); }
        let mut out = Vec::new();
        let show = |b: Band| format!("{:?}, {:.0} Hz {:+.2} dB, Q {:.3}", b.kind, b.freq, b.gain_db, b.q);
        for i in 0..INPUTS {
            for n in 0..4 {
                let saved = self.bands.borrow()[i][n];
                if let Some(device) = self.device_band(i, n)
                    && (device.kind.id() != saved.kind.id()
                        || device.freq as u16 != saved.freq as u16
                        || (device.gain_db - saved.gain_db).abs() > 1.0 / 128.0
                        || (device.q - saved.q).abs() > 1.0 / 128.0)
                {
                    out.push(format!("{} EQ band {}: {} vs saved {}", idmix_core::controls::input_name(i as u8), n + 1, show(device), show(saved)));
                }
            }
            if i < MIC && let Some(device) = self.device_phase[i].get() {
                let saved_kind = self.phase_kind(i);
                let saved = dsp::apf_record(saved_kind, self.phase[i].get().0);
                if matches!(device.kind, FilterType::Bypass | FilterType::AllPass1 | FilterType::AllPass2)
                    && (device.kind != saved_kind || (device.kind != FilterType::Bypass && dsp::record(&device) != saved))
                {
                    let describe = |kind, phase: f64| match kind {
                        FilterType::Bypass => "off".to_owned(),
                        FilterType::AllPass1 => format!("on, first order, {phase:.0}°"),
                        _ => format!("on, second order, {phase:.0}°"),
                    };
                    out.push(format!("Input {} phase: {} vs saved {}", i + 1,
                        describe(device.kind, dsp::apf_phase(&device).unwrap_or(self.phase[i].get().0)),
                        describe(saved_kind, self.phase[i].get().0)));
                }
            }
        }
        out
    }

    fn adopt_device(&self) {
        for i in 0..INPUTS {
            for n in 0..4 {
                if let Some(band) = self.device_band(i, n) {
                    self.bands.borrow_mut()[i][n] = band;
                }
            }
            if i < MIC && let Some(band) = self.device_phase[i].get() {
                match band.kind {
                    FilterType::Bypass => self.phase_on[i].set(false),
                    FilterType::AllPass1 | FilterType::AllPass2 => {
                        let knob = self.phase[i].get().0;
                        let phase = if dsp::record(&band) == dsp::apf_record(band.kind, knob) {
                            knob
                        } else {
                            dsp::apf_phase(&band).unwrap_or(knob)
                        };
                        self.phase_on[i].set(true);
                        self.phase[i].set((phase, band.kind == FilterType::AllPass2));
                    }
                    _ => {}
                }
            }
        }
        *self.device_bands.borrow_mut() = [[None; 4]; INPUTS];
        for phase in &self.device_phase { phase.set(None); }
        self.refresh();
    }

    pub fn sync(&self, choice: idmix_core::session::SyncChoice) {
        use idmix_core::session::SyncChoice;
        match choice {
            SyncChoice::ToDevice => {
                *self.device_bands.borrow_mut() = [[None; 4]; INPUTS];
                for phase in &self.device_phase { phase.set(None); }
                for input in 0..INPUTS {
                    for band in 0..4 { self.upload(input, band); }
                    if input < MIC { self.upload_phase(input); }
                }
            }
            SyncChoice::FromDevice | SyncChoice::Skip => self.adopt_device(),
        }
        if choice == SyncChoice::Skip { self.file.borrow_mut().take(); }
        self.resolved.set(true);
        self.save();
    }

    pub(super) fn load_text(&self, saved: &str) {
        // Missing bandon lines in old files mean enabled, including when switching devices.
        *self.bands.borrow_mut() = [USER_BAND_DEFAULTS; INPUTS];
        for i in 0..INPUTS {
            for enabled in &self.enabled[i] { enabled.set(true); }
            self.on[i].set(false);
            self.phase[i].set((90.0, true));
            self.polarity[i].set(false);
            self.phase_on[i].set(false);
        }
        for line in saved.lines() {
            let f: Vec<_> = line.split_whitespace().collect();
            let Some(i) = f.get(1).and_then(|v| v.parse::<usize>().ok()).filter(|i| *i < INPUTS) else { continue };
            match f.first().copied() {
                Some("band") if f.len() == 7 => {
                    let parsed = (|| {
                        let n = f[2].parse::<usize>().ok().filter(|n| *n < 4)?;
                        let id = f[3].parse::<u8>().ok()?;
                        let kind = dsp::parse_record(&[id, 0, 100, 0, 0, 0, 128, 0])?.kind;
                        let (freq, gain, q) = (parse_value(f[4])?, parse_value(f[5])?, parse_value(f[6])?);
                        Some((n, Band { kind, freq: freq.clamp(20.0, 20000.0), gain_db: gain.clamp(-GAIN_DB, GAIN_DB), q: q.clamp(0.5, 12.0) }))
                    })();
                    if let Some((n, band)) = parsed { self.bands.borrow_mut()[i][n] = band; }
                }
                Some("bandon") if f.len() == 4 => {
                    if let Ok(n @ 0..=3) = f[2].parse::<usize>() { self.enabled[i][n].set(f[3] != "0"); }
                }
                Some("phase") if f.len() == 4 => {
                    if let Some(knob) = parse_value(f[3]) { self.phase[i].set((knob.clamp(0.0, 180.0), f[2] == "2")); }
                }
                Some("on") if f.len() == 5 => {
                    self.on[i].set(f[2] == "1");
                    self.polarity[i].set(f[3] == "1");
                    self.phase_on[i].set(f[4] == "1");
                }
                _ => {}
            }
        }
    }

    pub(super) fn save(&self) {
        if self.writable.get() && self.file.borrow().is_some() {
            self.pending_save.borrow_mut().mark(Instant::now());
        }
    }

    pub fn save_if_due(&self) {
        let due = self.pending_save.borrow().due(Instant::now());
        if due { self.flush(); }
    }

    pub fn flush(&self) {
        if !self.writable.get() || self.pending_save.borrow().deadline.is_none() { return; }
        let file = self.file.borrow();
        let Some(path) = file.as_ref() else { return };
        let mut out = String::new();
        for (i, bands) in self.bands.borrow().iter().enumerate() {
            for (n, b) in bands.iter().enumerate() {
                let _ = writeln!(out, "band {i} {n} {} {} {} {}", b.kind.id(), b.freq, b.gain_db, b.q);
                let _ = writeln!(out, "bandon {i} {n} {}", u8::from(self.enabled[i][n].get()));
            }
            let (knob, second) = self.phase[i].get();
            let _ = writeln!(out, "phase {i} {} {knob}", if second { 2 } else { 1 });
            let _ = writeln!(out, "on {i} {} {} {}", u8::from(self.on[i].get()), u8::from(self.polarity[i].get()), u8::from(self.phase_on[i].get()));
        }
        let tmp = path.with_extension("eq.tmp");
        let result = std::fs::create_dir_all(path.parent().expect("EQ file has a parent"))
            .and_then(|()| std::fs::write(&tmp, out))
            .and_then(|()| std::fs::rename(&tmp, path));
        match result {
            Ok(()) => self.pending_save.borrow_mut().deadline = None,
            Err(e) => {
                eprintln!("idmix: saving the EQ failed: {e}");
                self.pending_save.borrow_mut().deadline = Some(Instant::now() + SAVE_DELAY);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn eq() -> Rc<Eq> { Eq::new(std::sync::mpsc::channel().0) }

    #[test]
    fn saves_coalesce_without_starving_during_a_continuous_drag() {
        let start = Instant::now();
        let mut pending = PendingSave::default();
        assert!(!pending.due(start));
        pending.mark(start);
        pending.mark(start + Duration::from_millis(200));
        pending.mark(start + Duration::from_millis(299));
        assert!(!pending.due(start + Duration::from_millis(299)));
        assert!(pending.due(start + SAVE_DELAY));
        pending.deadline = None;
        assert!(!pending.due(start + Duration::from_secs(1)));
        pending.mark(start + Duration::from_secs(1));
        assert!(!pending.due(start + Duration::from_millis(1299)));
        assert!(pending.due(start + Duration::from_millis(1300)));
    }

    #[test]
    fn sync_ignores_record_quantisation_but_keeps_real_band_changes() {
        let eq = eq();
        eq.has_saved.set(true);
        for input in 0..INPUTS {
            for (n, band) in USER_BAND_DEFAULTS.iter().enumerate() {
                let mut device = *band;
                if matches!(n, 0 | 3) { device.q = 182.0 / 256.0; }
                eq.receive(input as u8, FIRST_SLOT + n as u8, device);
            }
        }
        assert!(eq.differences().is_empty());

        let saved = USER_BAND_DEFAULTS[0];
        let mut device = Band { gain_db: 1.0 / 128.0, q: saved.q + 1.0 / 128.0, ..saved };
        eq.receive(0, FIRST_SLOT, device);
        assert!(eq.differences().is_empty());
        device.gain_db = 3.0 / 256.0;
        eq.receive(0, FIRST_SLOT, device);
        assert_eq!(eq.differences().len(), 1);
        device = Band { freq: 26.0, ..saved };
        eq.receive(0, FIRST_SLOT, device);
        assert_eq!(eq.differences().len(), 1);
        device = Band { kind: FilterType::HighPass2, ..saved };
        eq.receive(0, FIRST_SLOT, device);
        assert_eq!(eq.differences().len(), 1);
        device = Band { q: saved.q + 3.0 / 256.0, ..saved };
        eq.receive(0, FIRST_SLOT, device);
        assert_eq!(eq.differences().len(), 1);

        eq.bands.borrow_mut()[0] = [
            Band { kind: FilterType::HighPass2, freq: 70.0, gain_db: -1.5, q: 0.551 },
            Band { freq: 480.0, gain_db: 0.5, q: 1.148, ..USER_BAND_DEFAULTS[1] },
            Band { freq: 2743.0, q: 1.5, ..USER_BAND_DEFAULTS[2] },
            Band { freq: 10693.0, ..USER_BAND_DEFAULTS[3] },
        ];
        for (n, band) in [
            Band { freq: 114.0, gain_db: 2253.0 / 256.0, q: 182.0 / 256.0, ..USER_BAND_DEFAULTS[0] },
            Band { freq: 423.0, gain_db: 614.0 / 256.0, ..USER_BAND_DEFAULTS[1] },
            USER_BAND_DEFAULTS[2],
            Band { q: 182.0 / 256.0, ..USER_BAND_DEFAULTS[3] },
        ].into_iter().enumerate() {
            eq.receive(0, FIRST_SLOT + n as u8, band);
        }
        let differences = eq.differences();
        assert_eq!(differences.len(), 4);
        assert!(differences.iter().all(|line| line.starts_with("Input 1 EQ band ")));
    }

    #[test]
    fn demo_discards_the_previous_devices_save_destination_and_host_flags() {
        let eq = eq();
        *eq.file.borrow_mut() = Some(PathBuf::from("unused.eq"));
        eq.load_text("on 0 1 1 1\nbandon 0 1 0\n");
        eq.has_saved.set(true);
        eq.load_demo();
        assert!(eq.file.borrow().is_none());
        assert!(!eq.has_saved.get());
        assert!(!eq.on[0].get() && !eq.polarity[0].get() && !eq.phase_on[0].get());
        assert!(eq.enabled[0][1].get());
    }

    #[test]
    fn parses_numeric_fields_without_nonfinite_values() {
        assert_eq!(parse_value("1.2k"), Some(1200.0));
        assert_eq!(parse_value(" 250 "), Some(250.0));
        assert_eq!(parse_value("3.5"), Some(3.5));
        assert_eq!(parse_value("-6"), Some(-6.0));
        for invalid in ["NaN", "inf", "-inf", "1e999", "", "1.2kk"] { assert_eq!(parse_value(invalid), None); }
    }

    #[test]
    fn old_files_enable_all_bands_and_new_files_bypass_individual_slots() {
        let (tx, rx) = std::sync::mpsc::channel();
        let eq = Eq::new(tx);
        eq.enabled[0][1].set(false);
        eq.load_text("band 0 1 8 500 12 2\nphase 0 2 90\non 0 1 0 1\n");
        assert!(eq.enabled.iter().flatten().all(Cell::get));
        assert_eq!(eq.bands.borrow()[0][1].gain_db, 12.0);
        eq.load_text("band 0 1 8 500 12 2\nbandon 0 1 0\non 0 1 0 0\n");
        assert!(!eq.enabled[0][1].get());
        assert!((db_at(&eq.coeffs(0), 500.0)).abs() < 1e-8);
        eq.upload(0, 1);
        let Cmd::EqBand { band, slot, bypass, .. } = rx.recv().unwrap() else { panic!("expected EQ upload") };
        assert_eq!(band.kind, FilterType::Parametric);
        assert_eq!(slot, 5);
        assert!(bypass);
        eq.on[0].set(false);
        eq.upload(0, 0);
        assert!(matches!(rx.recv().unwrap(), Cmd::EqBand { bypass: true, .. }));
    }

    #[test]
    fn device_adoption_and_differences_preserve_host_flags() {
        let (tx, rx) = std::sync::mpsc::channel();
        let eq = Eq::new(tx);
        eq.load_text("band 0 1 8 500 0 2\nbandon 0 1 0\nphase 0 2 90\non 0 1 1 1\n");
        eq.has_saved.set(true);
        let band = Band { freq: 480.0, gain_db: 0.5, q: 294.0 / 256.0, ..USER_BAND_DEFAULTS[1] };
        eq.receive(0, 5, band);
        eq.receive(0, 4, dsp::parse_record(&[11, 0, 0, 0, 0, 0, 0, 0]).unwrap());
        eq.receive(0, 1, dsp::parse_record(&dsp::apf_record(FilterType::Bypass, 90.0)).unwrap());
        let diff = eq.differences();
        assert!(diff.iter().any(|d| d.contains("EQ band 2") && d.contains("480") && d.contains("500")));
        assert!(diff.iter().any(|d| d.contains("phase: off vs saved on")));
        eq.sync(idmix_core::session::SyncChoice::FromDevice);
        assert_eq!(eq.bands.borrow()[0][1], band);
        assert!(!eq.enabled[0][1].get());
        assert!(eq.on[0].get() && eq.polarity[0].get());
        assert!(!eq.phase_on[0].get());
        assert!(eq.differences().is_empty());
        assert!(rx.try_recv().is_err());
        assert_eq!(eq.bands.borrow()[0][0], USER_BAND_DEFAULTS[0]);
        // A later device echo must not undo an unrelated edit made while EQ is off.
        eq.bands.borrow_mut()[0][2].freq = 3000.0;
        eq.receive(0, 5, band);
        assert_eq!(eq.bands.borrow()[0][2].freq, 3000.0);
        eq.receive(0, 1, dsp::parse_record(&dsp::apf_record(FilterType::AllPass1, 135.0)).unwrap());
        assert!(eq.phase_on[0].get());
        let (phase, second) = eq.phase[0].get();
        assert!((phase - 135.0).abs() < 1.0 && !second);
        let wire = dsp::apf_record(FilterType::AllPass1, 135.0);
        assert_eq!(dsp::apf_record(FilterType::AllPass1, phase), wire);
        eq.receive(0, 1, dsp::parse_record(&wire).unwrap());
        assert_eq!(eq.phase[0].get(), (phase, false));
    }

    #[test]
    fn restoring_saved_eq_sends_saved_values_not_device_values() {
        let (tx, rx) = std::sync::mpsc::channel();
        let eq = Eq::new(tx);
        eq.receive(0, 5, Band { freq: 480.0, ..USER_BAND_DEFAULTS[1] });
        eq.sync(idmix_core::session::SyncChoice::ToDevice);
        let restored = rx.try_iter().find_map(|c| match c {
            Cmd::EqBand { input: 0, slot: 5, band, .. } => Some(band),
            _ => None,
        }).unwrap();
        assert_eq!(restored, USER_BAND_DEFAULTS[1]);
    }

    #[test]
    fn loaded_values_are_safe_and_gain_reaches_twelve_db() {
        let eq = eq();
        eq.load_text("band 0 1 8 NaN 12 2\nband 0 2 8 999999 -50 -2\n");
        assert_eq!(eq.bands.borrow()[0][1], USER_BAND_DEFAULTS[1]);
        assert_eq!(eq.bands.borrow()[0][2], Band { kind: FilterType::Parametric, freq: 20000.0, gain_db: -12.0, q: 0.5 });
        eq.set_value(0, 1, 12.0);
        assert_eq!(eq.bands.borrow()[0][0].gain_db, 12.0);
        assert!((db_at(&eq.coeffs(0), 20.0) - 12.0).abs() < 5.0);
    }
}
