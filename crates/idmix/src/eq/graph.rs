use super::*;

const F_LO: f64 = 20.0;
const DECADES: f64 = 3.0;
pub(super) const GRAPH_FS: f64 = 48000.0;
const BAND_COLOURS: [(f64, f64, f64); 4] = [(1.0, 0.66, 0.24), (0.36, 0.86, 0.55), (0.34, 0.68, 1.0), (0.85, 0.52, 0.96)];
const FREQ_LABELS: [(f64, &str); 10] = [
    (20.0, "20"), (50.0, "50"), (100.0, "100"), (200.0, "200"), (500.0, "500"),
    (1000.0, "1k"), (2000.0, "2k"), (5000.0, "5k"), (10000.0, "10k"), (20000.0, "20k"),
];


#[derive(Clone, Copy)]
pub(super) struct Plot { x: f64, y: f64, w: f64, h: f64, range: f64 }
impl Plot {
    pub(super) fn new(w: f64, h: f64, range: f64) -> Self {
        Self { x: 25.0, y: 30.0, w: (w - 76.0).max(1.0), h: (h - 54.0).max(1.0), range }
    }
    pub(super) fn x(self, freq: f64) -> f64 { self.x + x_of(freq, self.w) }
    pub(super) fn freq(self, x: f64) -> f64 { freq_of((x - self.x).clamp(0.0, self.w), self.w) }
    pub(super) fn y(self, db: f64) -> f64 { self.y + self.h * 0.5 * (1.0 - db / self.range) }
    pub(super) fn db(self, y: f64) -> f64 { (1.0 - (y - self.y) * 2.0 / self.h) * self.range }
    pub(super) fn node(self, b: Band) -> (f64, f64) {
        (self.x(b.freq), self.y(if has_gain(b.kind) { b.gain_db } else { 0.0 }).clamp(self.y + 10.0, self.y + self.h - 10.0))
    }
    pub(super) fn contains(self, x: f64, y: f64) -> bool {
        x >= self.x && x <= self.x + self.w && y >= self.y && y <= self.y + self.h
    }
}
pub(super) fn x_of(freq: f64, w: f64) -> f64 { (freq / F_LO).log10() / DECADES * w }
pub(super) fn freq_of(x: f64, w: f64) -> f64 { F_LO * 10f64.powf(x / w * DECADES) }

fn note_name(freq: f64) -> String {
    let note = 69.0 + 12.0 * (freq / 440.0).log2();
    let nearest = note.round() as i32;
    let name = ["C", "C♯", "D", "D♯", "E", "F", "F♯", "G", "G♯", "A", "A♯", "B"][nearest.rem_euclid(12) as usize];
    let cents = ((note - f64::from(nearest)) * 100.0).round() as i32;
    format!("{name}{} {cents:+} ct", nearest.div_euclid(12) - 1)
}
pub(super) fn hit_test(bands: &[Band; 4], plot: Plot, x: f64, y: f64) -> Option<usize> {
    bands.iter().enumerate().map(|(n, b)| {
        let (bx, by) = plot.node(*b);
        (n, (bx - x).hypot(by - y))
    }).min_by(|a, b| a.1.total_cmp(&b.1)).filter(|p| p.1 <= 18.0).map(|p| p.0)
}
pub(super) fn db_at(coeffs: &[[f64; 6]; 4], freq: f64) -> f64 {
    coeffs.iter().map(|c| 20.0 * dsp::magnitude(*c, freq, GRAPH_FS).max(1e-8).log10()).sum()
}
pub(super) fn text(cr: &gtk::cairo::Context, x: f64, y: f64, size: f64, value: &str) {
    cr.select_font_face("Onest", gtk::cairo::FontSlant::Normal, gtk::cairo::FontWeight::Normal);
    cr.set_font_size(size);
    cr.move_to(x, y);
    let _ = cr.show_text(value);
}

impl Eq {
    pub(super) fn coeffs(&self, input: usize) -> [[f64; 6]; 4] {
        let bands = self.bands.borrow()[input];
        std::array::from_fn(|n| {
            let mut b = bands[n];
            if !self.enabled[input][n].get() { b.kind = FilterType::Bypass; }
            dsp::svf(&b, GRAPH_FS)
        })
    }

    pub(super) fn draw_graph(&self, input: usize, area: &gtk::DrawingArea, cr: &gtk::cairo::Context, w: f64, h: f64, pointer: Option<(f64, f64)>) {
        let plot = Plot::new(w, h, self.ranges[input].get());
        cr.set_source_rgb(0.065, 0.065, 0.065);
        let _ = cr.paint();
        cr.set_line_width(1.0);
        for decade in [10.0, 100.0, 1000.0, 10000.0] {
            for multiple in 1..10 {
                let f = decade * f64::from(multiple);
                if !(20.0..=20000.0).contains(&f) { continue; }
                cr.set_source_rgba(1.0, 1.0, 1.0, if multiple == 1 { 0.18 } else { 0.07 });
                cr.move_to(plot.x(f).round() + 0.5, plot.y);
                cr.line_to(plot.x(f).round() + 0.5, plot.y + plot.h);
                let _ = cr.stroke();
            }
        }
        for n in -4..=4 {
            let db = f64::from(n) * plot.range / 4.0;
            let y = plot.y(db).round() + 0.5;
            cr.set_source_rgba(1.0, 1.0, 1.0, if n == 0 { 0.32 } else { 0.12 });
            cr.move_to(plot.x, y);
            cr.line_to(plot.x + plot.w, y);
            let _ = cr.stroke();
            cr.set_source_rgb(0.72, 0.72, 0.72);
            if n % 2 == 0 { text(cr, plot.x + plot.w + 10.0, y + 4.0, 10.0, &format!("{db:+.0}")); }
        }
        cr.set_source_rgb(0.72, 0.72, 0.72);
        for (f, label) in FREQ_LABELS {
            text(cr, plot.x(f) - if f == 20.0 { 0.0 } else { 9.0 }, h - 12.0, 10.0, label);
        }
        let on = self.on[input].get();
        let bands = self.bands.borrow()[input];
        let coeffs = self.coeffs(input);
        let hover = pointer.and_then(|(x, y)| hit_test(&bands, plot, x, y));
        let selected = self.selected[input].get();
        let _ = cr.save();
        cr.rectangle(plot.x, plot.y, plot.w, plot.h);
        cr.clip();
        // Cache one sample per two logical pixels for both the fills and sum curve.
        let count = (plot.w / 2.0).ceil() as usize;
        let samples: Vec<[f64; 4]> = (0..=count).map(|n| {
            let f = freq_of(n as f64 / count as f64 * plot.w, plot.w);
            coeffs.map(|c| 20.0 * dsp::magnitude(c, f, GRAPH_FS).max(1e-8).log10())
        }).collect();
        for n in 0..4 {
            if !self.enabled[input][n].get() { continue; }
            let (r, g, b) = if on { BAND_COLOURS[n] } else { (0.5, 0.53, 0.56) };
            cr.move_to(plot.x, plot.y(0.0));
            for (k, sample) in samples.iter().enumerate() { cr.line_to(plot.x + k as f64 / count as f64 * plot.w, plot.y(sample[n])); }
            cr.line_to(plot.x + plot.w, plot.y(0.0));
            cr.close_path();
            cr.set_source_rgba(r, g, b, if selected == n || hover == Some(n) { 0.23 } else { 0.10 });
            let _ = cr.fill();
        }
        cr.move_to(plot.x, plot.y(0.0));
        for (k, sample) in samples.iter().enumerate() { cr.line_to(plot.x + k as f64 / count as f64 * plot.w, plot.y(sample.iter().sum())); }
        cr.line_to(plot.x + plot.w, plot.y(0.0));
        cr.close_path();
        cr.set_source_rgba(0.886, 0.137, 0.102, if on { 0.09 } else { 0.025 });
        let _ = cr.fill();
        for (k, sample) in samples.iter().enumerate() {
            let (x, y) = (plot.x + k as f64 / count as f64 * plot.w, plot.y(sample.iter().sum()));
            if k == 0 { cr.move_to(x, y); } else { cr.line_to(x, y); }
        }
        if on { cr.set_source_rgb(0.95, 0.95, 0.95); } else { cr.set_source_rgb(0.55, 0.55, 0.55); }
        cr.set_line_width(2.5);
        let _ = cr.stroke();
        if let Some((x, y)) = pointer.filter(|(x, y)| plot.contains(*x, *y)) {
            cr.set_source_rgba(0.8, 0.85, 0.9, 0.13);
            cr.set_line_width(1.0);
            cr.set_dash(&[3.0, 4.0], 0.0);
            cr.move_to(x, plot.y); cr.line_to(x, plot.y + plot.h);
            cr.move_to(plot.x, y); cr.line_to(plot.x + plot.w, y);
            let _ = cr.stroke();
            cr.set_dash(&[], 0.0);
        }
        let _ = cr.restore();
        for (n, band) in bands.iter().enumerate() {
            cr.new_path();
            let (x, y) = plot.node(*band);
            let enabled = self.enabled[input][n].get();
            let (r, g, b) = if on && enabled { BAND_COLOURS[n] } else { (0.52, 0.56, 0.6) };
            if hover == Some(n) {
                cr.set_source_rgba(r, g, b, 0.16);
                cr.arc(x, y, 22.0, 0.0, std::f64::consts::TAU);
                let _ = cr.fill();
            }
            if selected == n {
                cr.set_source_rgba(r, g, b, 0.9);
                cr.set_line_width(1.3);
                cr.arc(x, y, 15.0, 0.0, std::f64::consts::TAU);
                let _ = cr.stroke();
            }
            cr.arc(x, y, if selected == n { 10.5 } else { 8.5 }, 0.0, std::f64::consts::TAU);
            if enabled { cr.set_source_rgb(r, g, b); let _ = cr.fill(); }
            else {
                cr.set_source_rgb(0.065, 0.075, 0.085); let _ = cr.fill_preserve();
                cr.set_source_rgb(r, g, b); cr.set_line_width(1.5); let _ = cr.stroke();
            }
            if enabled { cr.set_source_rgb(0.04, 0.05, 0.055); } else { cr.set_source_rgb(r, g, b); }
            text(cr, x - 3.5, y + 4.0, 11.0, &(n + 1).to_string());
        }
        cr.set_source_rgb(0.76, 0.76, 0.76);
        let readout = if let Some((x, _)) = pointer.filter(|(x, y)| plot.contains(*x, *y)) {
            let freq = plot.freq(x);
            format!("{freq:.0} Hz   ·   {}   ·   {:+.1} dB", note_name(freq), if on { db_at(&coeffs, freq) } else { 0.0 })
        } else if on { "Drag a band to shape your sound".to_owned() } else { "EQ bypassed · edit to prepare your curve".to_owned() };
        text(cr, 24.0, 25.0, 11.0, &readout);
        if area.has_focus() { cr.set_source_rgb(0.886, 0.137, 0.102); }
        else { cr.set_source_rgb(0.3, 0.3, 0.3); }
        cr.set_line_width(1.0);
        cr.rectangle(0.5, 0.5, w - 1.0, h - 1.0);
        let _ = cr.stroke();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn graph_coordinates_round_trip_and_hit_nearest_node() {
        for range in [3.0, 6.0, 12.0] {
            let plot = Plot::new(1000.0, 400.0, range);
            for freq in [20.0, 50.0, 440.0, 1000.0, 20000.0] { assert!((plot.freq(plot.x(freq)) - freq).abs() < 1e-7); }
            for db in [-range, 0.0, range] { assert!((plot.db(plot.y(db)) - db).abs() < 1e-8); }
            let (x, y) = plot.node(USER_BAND_DEFAULTS[2]);
            assert_eq!(hit_test(&USER_BAND_DEFAULTS, plot, x + 5.0, y + 5.0), Some(2));
            assert_eq!(hit_test(&USER_BAND_DEFAULTS, plot, x, y + 30.0), None);
        }
    }

    #[test]
    fn musical_note_names_include_octave_and_cents() {
        assert_eq!(note_name(440.0), "A4 +0 ct");
        assert_eq!(note_name(261.625565), "C4 +0 ct");
        assert_eq!(note_name(440.0 * 2f64.powf(0.25 / 12.0)), "A4 +25 ct");
    }
}
