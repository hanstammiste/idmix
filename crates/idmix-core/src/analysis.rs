//! Stereo meters and spectrum analysis for a stream of normalized PCM samples.

use std::f64::consts::TAU;

mod demo;
pub use demo::Demo;

pub const BANDS: usize = 36;
pub const FLOOR: f32 = -200.0;
const MIN_POWER: f64 = 1e-20;
const MAX_FFT: usize = 16384;
// Bound meter history to 32 MiB even if a caller supplies an unreasonable duration.
const MAX_WINDOW: usize = 1 << 22;
type Stereo = [f64; 2];

#[repr(C)]
#[derive(Clone, Copy)]
pub struct Settings {
    pub rms_seconds: f32,
    pub correlation_seconds: f32,
    pub release_db_per_second: f32,
    pub hold_seconds: f32,
    pub rms_plus3: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            rms_seconds: 0.3,
            correlation_seconds: 0.5,
            release_db_per_second: 20.0,
            hold_seconds: 2.0,
            rms_plus3: true,
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct Levels {
    pub peak: [f32; 2],
    pub peak_hold: [f32; 2],
    pub rms: [f32; 2],
    pub correlation: f32,
    pub bands: [f32; BANDS],
    pub band_peaks: [f32; BANDS],
    pub lufs_momentary: f32,
    pub lufs_short_term: f32,
    pub lufs_integrated: f32,
    pub true_peak: [f32; 2],
}

fn db(power: f64) -> f32 {
    (10.0 * power.max(MIN_POWER).log10()) as f32
}

fn nonnegative(value: f32, fallback: f32) -> f64 {
    if value.is_finite() {
        value.max(0.0).into()
    } else {
        fallback.into()
    }
}

#[derive(Default)]
struct Window {
    energy: Stereo,
    cross: f64,
    active: [usize; 2],
}

impl Window {
    fn update<const CORRELATION: bool>(&mut self, input: Stereo, old: Stereo) {
        for ch in 0..2 {
            self.active[ch] =
                self.active[ch] + usize::from(input[ch] != 0.0) - usize::from(old[ch] != 0.0);
            self.energy[ch] = if self.active[ch] == 0 {
                0.0
            } else {
                self.energy[ch] + (input[ch] * input[ch] - old[ch] * old[ch])
            };
        }
        if CORRELATION {
            self.cross = if self.active.contains(&0) {
                0.0
            } else {
                self.cross + (input[0] * input[1] - old[0] * old[1])
            };
        }
    }

    fn correlation(&self) -> f32 {
        let norm = (self.energy[0].max(0.0) * self.energy[1].max(0.0)).sqrt();
        if norm > 0.0 {
            (self.cross / norm).clamp(-1.0, 1.0) as f32
        } else {
            0.0
        }
    }
}

#[derive(Default)]
struct Hold {
    power: f64,
    at: usize,
}

impl Hold {
    fn update(&mut self, power: f64, frame: usize, duration: usize, decay: f64) {
        if frame.wrapping_sub(self.at) > duration {
            self.power = release(self.power, decay);
        }
        if power >= self.power {
            self.power = power;
            self.at = frame;
        }
    }
}

fn release(power: f64, decay: f64) -> f64 {
    if power > MIN_POWER {
        power * decay
    } else {
        0.0
    }
}

struct Section {
    b: f64,
    a1: f64,
    a2: f64,
    state: [Stereo; 2],
}

impl Section {
    fn new(a1: f64, a2: f64, omega: f64) -> Self {
        let (sin, cos) = omega.sin_cos();
        let b = ((1.0 + a2) * cos + a1).hypot((1.0 - a2) * sin) / (2.0 * sin);
        Self {
            b,
            a1,
            a2,
            state: [[0.0; 2]; 2],
        }
    }

    fn from_analog_pole(re: f64, im: f64, omega: f64) -> Self {
        let denom = (1.0 - re).powi(2) + im * im;
        let a1 = -2.0 * (1.0 - re * re - im * im) / denom;
        let a2 = ((1.0 + re).powi(2) + im * im) / denom;
        Self::new(a1, a2, omega)
    }

    #[inline]
    fn process(&mut self, input: Stereo) -> Stereo {
        std::array::from_fn(|ch| {
            let feed = self.b * input[ch];
            let out = feed + self.state[0][ch];
            self.state[0][ch] = self.state[1][ch] - self.a1 * out;
            self.state[1][ch] = -feed - self.a2 * out;
            out
        })
    }
}

struct Band {
    sections: [Section; 3],
    energy: Stereo,
    hold: Hold,
}

impl Band {
    fn new(frequency: f64, sample_rate: f64) -> Self {
        // IEC base-10 centers and lower edges. Prewarp both, so the upper edge
        // compresses near Nyquist without shifting the band's calibrated center.
        let omega = TAU * frequency / sample_rate;
        let center = (omega / 2.0).tan();
        let lower = (omega / 2.0 / 10.0_f64.powf(0.05)).tan();
        let c2 = center * center;
        let width = c2 / lower - lower;

        // Low-pass to band-pass transform of the three Butterworth poles,
        // followed by the bilinear transform: six poles, zeros at DC and Nyquist.
        let norm = 1.0 + width + c2;
        let real = Section::new(2.0 * (c2 - 1.0) / norm, (1.0 - width + c2) / norm, omega);
        let re = -width / 2.0;
        let im = width * 3.0_f64.sqrt() / 2.0;
        let disc_re = re * re - im * im - 4.0 * c2;
        let disc_im = 2.0 * re * im;
        let root_im = -(0.5 * (disc_re.hypot(disc_im) - disc_re)).sqrt();
        let root_re = disc_im / (2.0 * root_im);
        let far_re = (re - root_re) / 2.0;
        let far_im = (im - root_im) / 2.0;
        let ratio = c2 / (far_re * far_re + far_im * far_im);
        let far = Section::from_analog_pole(far_re, far_im, omega);
        let near = Section::from_analog_pole(far_re * ratio, -far_im * ratio, omega);
        Self {
            sections: [real, far, near],
            energy: [0.0; 2],
            hold: Hold::default(),
        }
    }

    fn power(&self) -> f64 {
        self.energy[0].max(self.energy[1])
    }

    #[inline]
    fn process(&mut self, input: Stereo, smooth: f64, frame: usize, hold: usize, decay: f64) {
        let [a, b, c] = &mut self.sections;
        let out = c.process(b.process(a.process(input)));
        for (energy, sample) in self.energy.iter_mut().zip(out) {
            *energy += smooth * (sample * sample - *energy);
        }
        self.hold.update(self.power(), frame, hold, decay);
    }
}

const LOUDNESS_OFFSET: f64 = 0.691;
const ABSOLUTE_GATE: f64 = -70.0;
const LONG_WINDOW: usize = 30;
const LOUDNESS_CHUNKS: usize = LONG_WINDOW + 1;
const MOMENTARY_CHUNKS: usize = 4;

struct LoudnessFilter {
    b: [f64; 3],
    a: [f64; 2],
    state: [Stereo; 2],
}

impl LoudnessFilter {
    fn new(b: [f64; 3], a: [f64; 2]) -> Self {
        Self {
            b,
            a,
            state: [[0.0; 2]; 2],
        }
    }

    #[inline]
    fn process(&mut self, input: Stereo) -> Stereo {
        std::array::from_fn(|ch| {
            let x = input[ch];
            let y = self.b[0] * x + self.state[0][ch];
            self.state[0][ch] = self.b[1] * x - self.a[0] * y + self.state[1][ch];
            self.state[1][ch] = self.b[2] * x - self.a[1] * y;
            y
        })
    }
}

fn k_weighting(rate: f64) -> [LoudnessFilter; 2] {
    let coefficients = |frequency: f64, q: f64| {
        let k = (std::f64::consts::PI * frequency / rate).tan();
        let square = k * k;
        let norm = 1.0 + k / q + square;
        (
            k / q,
            square,
            norm,
            [2.0 * (square - 1.0) / norm, (1.0 - k / q + square) / norm],
        )
    };
    // Bilinear transform of the BS.1770 shelf and RLB high-pass, as in libebur128.
    let (kq, square, norm, a) = coefficients(1681.974450955533, 0.7071752369554196);
    let high = 10.0_f64.powf(3.999843853973347 / 20.0);
    let middle = high.powf(0.4996667741545416);
    let shelf = LoudnessFilter::new(
        [
            (high + middle * kq + square) / norm,
            2.0 * (square - high) / norm,
            (high - middle * kq + square) / norm,
        ],
        a,
    );
    let (_, _, _, a) = coefficients(38.13547087602444, 0.5003270373238773);
    [shelf, LoudnessFilter::new([1.0, -2.0, 1.0], a)]
}

fn lufs(power: f64) -> f64 {
    10.0 * power.log10() - LOUDNESS_OFFSET
}

#[derive(Clone, Copy, Default)]
struct LoudnessBin {
    count: u64,
    energy: f64,
}

impl LoudnessBin {
    fn add(&mut self, energy: f64) {
        self.count += 1;
        self.energy += energy;
    }

    fn mean(self) -> f64 {
        if self.count == 0 {
            0.0
        } else {
            self.energy / self.count as f64
        }
    }
}

struct IntegratedLoudness {
    bins: Vec<LoudnessBin>,
    total: LoudnessBin,
    highest: usize,
    value: f32,
    absolute_power: f64,
}

impl IntegratedLoudness {
    fn new() -> Self {
        Self {
            // 0.1 LU through +800 LUFS, including headroom for compensated float PCM.
            bins: vec![LoudnessBin::default(); 8701],
            total: LoudnessBin::default(),
            highest: 0,
            value: FLOOR,
            absolute_power: 10.0_f64.powf((ABSOLUTE_GATE + LOUDNESS_OFFSET) / 10.0),
        }
    }

    fn index(&self, energy: f64) -> usize {
        (((lufs(energy) - ABSOLUTE_GATE) * 10.0) as usize).min(self.bins.len() - 1)
    }

    fn add(&mut self, energy: f64) {
        if energy <= self.absolute_power {
            return;
        }
        let index = self.index(energy);
        self.bins[index].add(energy);
        self.total.add(energy);
        self.highest = self.highest.max(index);
        let gate = (self.total.mean() * 0.1).max(self.absolute_power);
        let first = self.index(gate);
        let mut gated = LoudnessBin::default();
        for (i, bin) in self.bins[first..=self.highest].iter().enumerate() {
            // shortcut: gate the boundary bin by its mean; use finer bins for more precision.
            if i != 0 || bin.mean() > gate {
                gated.count += bin.count;
                gated.energy += bin.energy;
            }
        }
        self.value = (lufs(gated.mean()) as f32).max(FLOOR);
    }

    fn reset(&mut self) {
        self.bins[..=self.highest].fill(LoudnessBin::default());
        self.total = LoudnessBin::default();
        self.highest = 0;
        self.value = FLOOR;
    }
}

struct Loudness {
    filters: [LoudnessFilter; 2],
    hop: usize,
    prefix: Vec<f64>,
    chunk: usize,
    completed: usize,
    frames: usize,
    partial: f64,
    until_block: usize,
    integrated: IntegratedLoudness,
}

impl Loudness {
    fn new(rate: f64) -> Self {
        let hop = ((rate / 10.0).round() as usize).clamp(1, MAX_WINDOW / LOUDNESS_CHUNKS);
        Self {
            filters: k_weighting(if rate > 0.0 { rate } else { 48_000.0 }),
            hop,
            prefix: vec![0.0; hop * LOUDNESS_CHUNKS],
            chunk: 0,
            completed: 0,
            frames: 0,
            partial: 0.0,
            until_block: MOMENTARY_CHUNKS * hop,
            integrated: IntegratedLoudness::new(),
        }
    }

    #[inline]
    fn process(&mut self, input: Stereo) {
        let [shelf, high_pass] = &mut self.filters;
        let [left, right] = high_pass.process(shelf.process(input));
        self.partial += left * left + right * right;
        self.prefix[self.chunk * self.hop + self.frames] = self.partial;
        self.frames += 1;
        if self.frames == self.hop {
            self.frames = 0;
            self.partial = 0.0;
            self.chunk = (self.chunk + 1) % LOUDNESS_CHUNKS;
            self.completed = (self.completed + 1).min(LONG_WINDOW);
        }
        self.until_block -= 1;
        if self.until_block == 0 {
            self.integrated.add(self.mean(MOMENTARY_CHUNKS));
            self.until_block = self.hop;
        }
    }

    fn mean(&self, chunks: usize) -> f64 {
        if self.completed < chunks {
            return 0.0;
        }
        // Per-hop prefix sums give sample-accurate windows without long-running sum drift.
        let mut energy = self.partial;
        for age in 1..=chunks {
            let start = (self.chunk + LOUDNESS_CHUNKS - age) % LOUDNESS_CHUNKS * self.hop;
            let skip = if age == chunks && self.frames != 0 {
                self.prefix[start + self.frames - 1]
            } else {
                0.0
            };
            energy += self.prefix[start + self.hop - 1] - skip;
        }
        energy / (chunks * self.hop) as f64
    }

    fn reset_integrated(&mut self) {
        self.until_block = MOMENTARY_CHUNKS * self.hop;
        self.integrated.reset();
    }

    fn reset(&mut self) {
        for filter in &mut self.filters {
            filter.state = [[0.0; 2]; 2];
        }
        self.chunk = 0;
        self.completed = 0;
        self.frames = 0;
        self.partial = 0.0;
        self.reset_integrated();
    }
}

const TRUE_PEAK_TAPS: usize = 48;
const TRUE_PEAK_DELAY: usize = TRUE_PEAK_TAPS / 2;

struct TruePeak {
    phases: Vec<[f64; TRUE_PEAK_TAPS]>,
    history: [Stereo; TRUE_PEAK_TAPS],
    next: usize,
    skip: usize,
    peak: Stereo,
}

impl TruePeak {
    fn new(rate: f64) -> Self {
        let factor = if rate <= 48_000.0 {
            4
        } else if rate <= 96_000.0 {
            2
        } else {
            1
        };
        // BS.1770 Annex 2 oversampling: the integer phase is the input itself.
        // Blackman-window the fractional delays and normalize each phase at DC.
        let phases = (1..factor)
            .map(|phase| {
                let center = (TRUE_PEAK_DELAY - 1) as f64 + f64::from(phase) / f64::from(factor);
                let mut taps = std::array::from_fn(|i| {
                    let x = std::f64::consts::PI * (i as f64 - center);
                    let angle = x / TRUE_PEAK_DELAY as f64;
                    x.sin() / x * (0.42 + 0.5 * angle.cos() + 0.08 * (2.0 * angle).cos())
                });
                let dc: f64 = taps.iter().sum();
                for tap in &mut taps {
                    *tap /= dc;
                }
                taps
            })
            .collect();
        Self {
            phases,
            history: [[0.0; 2]; TRUE_PEAK_TAPS],
            next: 0,
            skip: TRUE_PEAK_DELAY,
            peak: [0.0; 2],
        }
    }

    #[inline]
    fn process(&mut self, input: Stereo) {
        self.peak[0] = self.peak[0].max(input[0].abs());
        self.peak[1] = self.peak[1].max(input[1].abs());
        if self.phases.is_empty() {
            return;
        }

        self.history[self.next] = input;
        self.next = (self.next + 1) % TRUE_PEAK_TAPS;
        if self.skip != 0 {
            self.skip -= 1;
            return;
        }
        let (newer, older) = self.history.split_at(self.next);
        for taps in &self.phases {
            let (early, late) = taps.split_at(older.len());
            let mut left = 0.0;
            let mut right = 0.0;
            for (&[l, r], &h) in older.iter().zip(early).chain(newer.iter().zip(late)) {
                left += l * h;
                right += r * h;
            }
            self.peak[0] = self.peak[0].max(left.abs());
            self.peak[1] = self.peak[1].max(right.abs());
        }
    }

    fn reset_maximum(&mut self) {
        self.peak = [0.0; 2];
        // Keep the filter continuous, but skip delayed peaks from before the reset.
        self.skip = TRUE_PEAK_DELAY;
    }

    fn reset(&mut self) {
        self.reset_maximum();
        self.history.fill([0.0; 2]);
        self.next = 0;
    }
}

pub struct Analyzer {
    rate: f64,
    plus3: bool,
    rms_window: usize,
    corr_window: usize,
    hold_frames: usize,
    decay: f64,
    band_smooth: f64,
    frame: usize,
    filled: usize,
    history: Vec<[f32; 2]>,
    rms: Window,
    corr: Window,
    peak: Stereo,
    peak_hold: [Hold; 2],
    bands: Vec<Band>,
    loudness: Loudness,
    true_peak: TruePeak,
    spectrum: Vec<Complex>,
    derivative: Vec<Complex>,
    rows: Vec<f64>,
}

impl Analyzer {
    pub fn new(sample_rate: f64) -> Self {
        let rate = if sample_rate.is_finite() && sample_rate > 0.0 {
            sample_rate
        } else {
            0.0
        };
        let bands = (0..BANDS)
            .map(|band| 1000.0 * 10.0_f64.powf((band as f64 - 17.0) / 10.0))
            .take_while(|&frequency| frequency < rate / 2.0)
            .map(|frequency| Band::new(frequency, rate))
            .collect();
        let mut analyzer = Self {
            rate,
            plus3: false,
            rms_window: 0,
            corr_window: 0,
            hold_frames: 0,
            decay: 0.0,
            band_smooth: 0.0,
            frame: 0,
            filled: 0,
            history: vec![[0.0; 2]; MAX_FFT],
            rms: Window::default(),
            corr: Window::default(),
            peak: [0.0; 2],
            peak_hold: Default::default(),
            bands,
            loudness: Loudness::new(rate),
            true_peak: TruePeak::new(rate),
            spectrum: vec![Complex::default(); MAX_FFT],
            derivative: vec![Complex::default(); MAX_FFT],
            rows: Vec::new(),
        };
        analyzer.set(Settings::default());
        analyzer
    }

    pub fn set(&mut self, settings: Settings) {
        let defaults = Settings::default();
        let rms_seconds = nonnegative(settings.rms_seconds, defaults.rms_seconds);
        let frames = |seconds: f64| (seconds * self.rate).round() as usize;
        let rms_window = frames(rms_seconds).clamp(1, MAX_WINDOW);
        let corr_window = frames(nonnegative(
            settings.correlation_seconds,
            defaults.correlation_seconds,
        ))
        .clamp(1, MAX_WINDOW);
        self.hold_frames = frames(nonnegative(settings.hold_seconds, defaults.hold_seconds));
        self.plus3 = settings.rms_plus3;
        let release_rate = nonnegative(
            settings.release_db_per_second,
            defaults.release_db_per_second,
        );
        self.decay = 10.0_f64.powf(-release_rate / (10.0 * self.rate.max(f64::MIN_POSITIVE)));
        self.band_smooth = -(-2.0 / (rms_seconds * self.rate)).exp_m1();

        if rms_window != self.rms_window {
            self.rms_window = rms_window;
            self.rms = self.window::<false>(rms_window);
        }
        if corr_window != self.corr_window {
            self.corr_window = corr_window;
            self.corr = self.window::<true>(corr_window);
        }
        let capacity = rms_window.max(corr_window).next_power_of_two();
        if capacity > self.history.len() {
            let mut history = vec![[0.0; 2]; capacity];
            for age in 1..=self.filled {
                let index = self.frame.wrapping_sub(age);
                history[index & (capacity - 1)] = self.history[index & (self.history.len() - 1)];
            }
            self.history = history;
        }
    }

    #[inline]
    fn previous(&self, age: usize) -> [f32; 2] {
        if age <= self.filled {
            self.history[self.frame.wrapping_sub(age) & (self.history.len() - 1)]
        } else {
            [0.0; 2]
        }
    }

    fn window<const CORRELATION: bool>(&self, len: usize) -> Window {
        let mut window = Window::default();
        for age in (1..=len.min(self.filled)).rev() {
            window.update::<CORRELATION>(self.previous(age).map(f64::from), [0.0; 2]);
        }
        window
    }

    fn store(&mut self, samples: [f32; 2]) {
        let index = self.frame & (self.history.len() - 1);
        self.history[index] = samples;
        self.filled = (self.filled + 1).min(self.history.len());
        self.frame = self.frame.wrapping_add(1);
    }

    /// Feed an analyzer dedicated to spectrogram columns, without running the level meters.
    /// Use a separate analyzer for level measurements, since their running windows must see each sample.
    pub fn process_spectrum(&mut self, left: &[f32], right: &[f32]) {
        for (&left, &right) in left.iter().zip(right) {
            self.store([left, right].map(|x| if x.is_finite() { x } else { 0.0 }));
        }
    }

    pub fn process(&mut self, left: &[f32], right: &[f32]) {
        if self.rate == 0.0 {
            return;
        }
        for (&left, &right) in left.iter().zip(right) {
            let samples = [left, right].map(|x| if x.is_finite() { x } else { 0.0 });
            let input = samples.map(f64::from);
            let rms_old = self.previous(self.rms_window).map(f64::from);
            let corr_old = self.previous(self.corr_window).map(f64::from);
            self.rms.update::<false>(input, rms_old);
            self.corr.update::<true>(input, corr_old);
            for (ch, sample) in input.into_iter().enumerate() {
                let power = sample * sample;
                self.peak[ch] = power.max(release(self.peak[ch], self.decay));
                self.peak_hold[ch].update(power, self.frame, self.hold_frames, self.decay);
            }
            self.true_peak.process(input);
            // A sub-floor pilot keeps the recursive filter states out of denormal territory.
            let pilot = if self.frame & 2 == 0 { 1e-24 } else { -1e-24 };
            let input = input.map(|sample| sample + pilot);
            self.loudness.process(input);
            for band in &mut self.bands {
                band.process(
                    input,
                    self.band_smooth,
                    self.frame,
                    self.hold_frames,
                    self.decay,
                );
            }
            self.store(samples);
        }
    }

    pub fn levels(&self) -> Levels {
        let scale = if self.plus3 { 2.0 } else { 1.0 };
        let count = self.filled.min(self.rms_window).max(1) as f64;
        let mut levels = Levels {
            peak: self.peak.map(db),
            peak_hold: std::array::from_fn(|ch| db(self.peak_hold[ch].power)),
            rms: self.rms.energy.map(|energy| db(energy / count * scale)),
            correlation: self.corr.correlation(),
            bands: [FLOOR; BANDS],
            band_peaks: [FLOOR; BANDS],
            lufs_momentary: (lufs(self.loudness.mean(MOMENTARY_CHUNKS)) as f32).max(FLOOR),
            lufs_short_term: (lufs(self.loudness.mean(LONG_WINDOW)) as f32).max(FLOOR),
            lufs_integrated: self.loudness.integrated.value,
            true_peak: self.true_peak.peak.map(|peak| db(peak * peak)),
        };
        for (i, band) in self.bands.iter().enumerate() {
            levels.bands[i] = db(band.power() * scale);
            levels.band_peaks[i] = db(band.hold.power * scale);
        }
        levels
    }

    pub fn reset_loudness(&mut self) {
        self.loudness.reset_integrated();
        self.true_peak.reset_maximum();
    }

    pub fn reset(&mut self) {
        self.loudness.reset();
        self.true_peak.reset();
        self.frame = 0;
        self.filled = 0;
        self.rms = Window::default();
        self.corr = Window::default();
        self.peak = [0.0; 2];
        self.peak_hold = Default::default();
        for band in &mut self.bands {
            band.energy = [0.0; 2];
            band.hold = Hold::default();
            for section in &mut band.sections {
                section.state = [[0.0; 2]; 2];
            }
        }
    }

    /// Compute a log-spaced spectrogram column from the newest `fft_size` samples.
    /// Channels 0–3 are left, right, mid and side. Missing history is zero-padded.
    /// A full-scale sine is approximately 0 dB. Reassignment sharpens frequency peaks.
    pub fn column(
        &mut self,
        channel: u32,
        fft_size: usize,
        reassign: bool,
        f_min: f64,
        f_max: f64,
        out_db: &mut [f32],
    ) {
        if self.rate == 0.0
            || !(512..=MAX_FFT).contains(&fft_size)
            || !fft_size.is_power_of_two()
            || channel > 3
            || !(f_min > 0.0 && f_max > f_min && f_max.is_finite())
            || out_db.is_empty()
        {
            out_db.fill(FLOOR);
            return;
        }
        let n = fft_size as f64;
        for i in 0..fft_size {
            let [l, r] = self.previous(fft_size - i).map(f64::from);
            let sample = match channel {
                0 => l,
                1 => r,
                2 => (l + r) * 0.5,
                _ => (l - r) * 0.5,
            };
            let (sin, cos) = (TAU * i as f64 / n).sin_cos();
            self.spectrum[i] = Complex::real(0.5 * (1.0 - cos) * sample);
            if reassign {
                self.derivative[i] = Complex::real(0.5 * sin * sample);
            }
        }
        fft(&mut self.spectrum[..fft_size]);
        if reassign {
            fft(&mut self.derivative[..fft_size]);
        }
        self.rows.resize(out_db.len(), 0.0);
        self.rows.fill(0.0);
        let log_min = f_min.ln();
        let row_scale = (out_db.len() - 1) as f64 / (f_max.ln() - log_min);
        let bin_hz = self.rate / n;
        let scale = (4.0 / n).powi(2);
        for k in 1..=fft_size / 2 {
            let x = self.spectrum[k];
            let power = x.re * x.re + x.im * x.im;
            let nyquist = k == fft_size / 2;
            let offset = if reassign && !nyquist && power > 0.0 {
                let d = self.derivative[k];
                // The derivative-window transform estimates the offset in bins.
                (d.im * x.re - d.re * x.im) / power
            } else {
                0.0
            };
            let frequency = (k as f64 - offset) * bin_hz;
            if !(f_min..=f_max.min(self.rate / 2.0)).contains(&frequency) {
                continue;
            }
            let row = (((frequency.ln() - log_min) * row_scale).round() as usize)
                .min(self.rows.len() - 1);
            let power = power * scale * if nyquist { 0.25 } else { 1.0 };
            if reassign && !nyquist {
                // A Hann window spreads a bin-centered tone over three bins (1.5x power).
                self.rows[row] += power * (2.0 / 3.0);
            } else {
                self.rows[row] = self.rows[row].max(power);
            }
        }
        // At low frequencies several rows fall between two bins: fill those from the
        // neighbouring bins instead of leaving black stripes. Reassigned points stay as they are.
        if !reassign {
            for (row, power) in self.rows.iter_mut().enumerate() {
                let bin = (log_min + row as f64 / row_scale).exp() / bin_hz;
                if *power > 0.0 || bin >= (fft_size / 2) as f64 {
                    continue;
                }
                let at = |k: usize| {
                    let x = self.spectrum[k];
                    (x.re * x.re + x.im * x.im) * scale
                };
                let (low, part) = (bin as usize, bin.fract());
                *power = at(low) * (1.0 - part) + at(low + 1) * part;
            }
        }
        for (out, &power) in out_db.iter_mut().zip(&self.rows) {
            *out = db(power);
        }
    }
}

#[derive(Clone, Copy, Default)]
struct Complex {
    re: f64,
    im: f64,
}

impl Complex {
    fn real(re: f64) -> Self {
        Self { re, im: 0.0 }
    }

    fn mul(self, rhs: Self) -> Self {
        Self {
            re: self.re * rhs.re - self.im * rhs.im,
            im: self.re * rhs.im + self.im * rhs.re,
        }
    }
}

fn fft(values: &mut [Complex]) {
    let shift = usize::BITS - values.len().trailing_zeros();
    for i in 1..values.len() {
        let j = i.reverse_bits() >> shift;
        if i < j {
            values.swap(i, j);
        }
    }
    let mut width = 2;
    while width <= values.len() {
        let (im, re) = (-TAU / width as f64).sin_cos();
        let step = Complex { re, im };
        for block in values.chunks_exact_mut(width) {
            let (low, high) = block.split_at_mut(width / 2);
            let mut phase = Complex::real(1.0);
            for (even, odd) in low.iter_mut().zip(high) {
                let v = phase.mul(*odd);
                *odd = Complex {
                    re: even.re - v.re,
                    im: even.im - v.im,
                };
                *even = Complex {
                    re: even.re + v.re,
                    im: even.im + v.im,
                };
                phase = phase.mul(step);
            }
        }
        width *= 2;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{f64::consts::PI, hint::black_box, time::Instant};

    const RATE: usize = 48_000;
    const SINE_RMS: f32 = -3.0103;

    fn tone(rate: usize, n: usize, hz: f64, amplitude: f64, phase: f64) -> Vec<f32> {
        (0..n)
            .map(|i| (amplitude * (TAU * hz * i as f64 / rate as f64 + phase).sin()) as f32)
            .collect()
    }

    fn close(actual: f32, expected: f32, tolerance: f32) {
        assert!(
            (actual - expected).abs() <= tolerance,
            "expected {expected} ± {tolerance}, got {actual}"
        );
    }

    #[test]
    fn sample_peak_and_rms_reference_levels() {
        let mut analyzer = Analyzer::new(RATE as f64);
        for (amplitude, peak_db) in [(1.0, 0.0), (0.5, -6.0206), (0.1, -20.0)] {
            // End on a sample peak so the sample-release envelope is not dropping.
            let sine = tone(RATE, 24_001, 1000.0, amplitude, PI / 2.0);
            for rms_plus3 in [false, true] {
                analyzer.reset();
                analyzer.set(Settings {
                    rms_plus3,
                    ..Settings::default()
                });
                analyzer.process(&sine, &sine);
                let levels = analyzer.levels();
                close(levels.peak[0], peak_db, 0.05);
                close(
                    levels.rms[0],
                    peak_db + if rms_plus3 { 0.0 } else { SINE_RMS },
                    0.1,
                );
            }
        }
    }

    fn loudness(levels: Levels) -> [f32; 3] {
        [levels.lufs_momentary, levels.lufs_short_term, levels.lufs_integrated]
    }

    #[test]
    fn loudness_reference_tone_and_window_lengths() {
        for rate in [44_100, RATE, 96_000, 192_000] {
            let mut analyzer = Analyzer::new(rate as f64);
            let sine = tone(rate, rate * 3, 1000.0, 10.0_f64.powf(-23.0 / 20.0), 0.0);
            let momentary = rate * 2 / 5;
            analyzer.process(&sine[..momentary - 1], &sine[..momentary - 1]);
            assert_eq!(loudness(analyzer.levels()), [FLOOR; 3]);
            analyzer.process(&sine[momentary - 1..momentary], &sine[momentary - 1..momentary]);
            let [m, s, i] = loudness(analyzer.levels());
            close(m, -23.0, 0.1);
            assert_eq!(s, FLOOR);
            close(i, -23.0, 0.1);
            analyzer.process(&sine[momentary..], &sine[momentary..]);
            let calibrated = loudness(analyzer.levels());
            for value in calibrated {
                close(value, -23.0, 0.1);
            }
            analyzer.set(Settings {
                rms_plus3: false,
                release_db_per_second: 2.0,
                ..Settings::default()
            });
            analyzer.process(&sine[..momentary], &sine[..momentary]);
            for value in loudness(analyzer.levels()) {
                close(value, -23.0, 0.1);
            }
        }
    }

    #[test]
    fn integrated_gates_quiet_blocks_and_reset_preserves_live_windows() {
        let mut analyzer = Analyzer::new(RATE as f64);
        let signal = |db: f64| tone(RATE, RATE * 3 + 137, 1000.0, 10.0_f64.powf(db / 20.0), 0.0);
        let silence = vec![0.0; RATE * 3];
        analyzer.process(&silence, &silence);
        assert_eq!(loudness(analyzer.levels()), [FLOOR; 3]);
        let below_absolute = signal(-72.0);
        analyzer.process(&below_absolute, &below_absolute);
        let [m, s, i] = loudness(analyzer.levels());
        close(m, -72.0, 0.1);
        close(s, -72.0, 0.1);
        assert_eq!(i, FLOOR);

        analyzer.reset();
        let loud = signal(-23.0);
        let quiet = signal(-43.0);
        analyzer.process(&loud, &loud);
        analyzer.process(&quiet, &quiet);
        let [m, s, i] = loudness(analyzer.levels());
        close(m, -43.0, 0.1);
        close(s, -43.0, 0.1);
        // Three overlapping transition blocks mix the two sections; quiet-only blocks do not pass.
        close(i, -23.22, 0.1);
        analyzer.reset_loudness();
        assert_eq!(loudness(analyzer.levels()), [m, s, FLOOR]);
        let first_block = RATE * 2 / 5;
        let continuation = &quiet[quiet.len() - first_block..];
        analyzer.process(&continuation[..first_block - 1], &continuation[..first_block - 1]);
        assert_eq!(analyzer.levels().lufs_integrated, FLOOR);
        analyzer.process(&continuation[first_block - 1..], &continuation[first_block - 1..]);
        close(analyzer.levels().lufs_integrated, -43.0, 0.1);
    }

    #[test]
    fn stereo_correlation_and_silence_eviction() {
        let sine = tone(RATE, RATE / 2, 1000.0, 0.6, 0.0);
        let cosine = tone(RATE, RATE / 2, 1000.0, 0.2, PI / 2.0);
        let inverted: Vec<_> = sine.iter().map(|&x| -x).collect();
        let zero = vec![0.0; RATE / 2];
        let mut analyzer = Analyzer::new(RATE as f64);
        for (right, expected) in [
            (&sine, 1.0),
            (&inverted, -1.0),
            (&cosine, 0.0),
            (&zero, 0.0),
        ] {
            analyzer.process(&sine, right);
            close(analyzer.levels().correlation, expected, 1e-6);
        }
        analyzer.process(&zero, &zero);
        assert_eq!(analyzer.levels().correlation, 0.0);
        assert_eq!(analyzer.levels().rms, [FLOOR; 2]);
    }

    #[test]
    fn third_octaves_are_calibrated_and_reject_adjacent_tones() {
        for rate in [RATE, 96_000] {
            let mut analyzer = Analyzer::new(rate as f64);
            let sine = tone(rate, rate, 1000.0, 0.1, 0.0);
            let zero = vec![0.0; sine.len()];
            analyzer.process(&zero, &sine);
            for rms_plus3 in [false, true] {
                analyzer.set(Settings {
                    rms_plus3,
                    ..Settings::default()
                });
                let levels = analyzer.levels();
                let center = levels.bands[17];
                close(center, levels.rms[1], 0.5);
                close(levels.band_peaks[17], levels.rms[1], 0.5);
                assert!(levels.bands[16] <= center - 15.0, "{:?}", levels.bands);
                assert!(levels.bands[18] <= center - 15.0, "{:?}", levels.bands);
                let above_nyquist = if rate == RATE { 31 } else { 34 };
                for i in above_nyquist..BANDS {
                    assert_eq!(levels.bands[i], FLOOR);
                    assert_eq!(levels.band_peaks[i], FLOOR);
                }
            }

            // The highest usable band still centers correctly with a warped upper edge.
            analyzer.reset();
            let index = if rate == RATE { 30 } else { 33 };
            let hz = 1000.0 * 10.0_f64.powf((index as f64 - 17.0) / 10.0);
            let sine = tone(rate, rate, hz, 1.0, 0.0);
            analyzer.process(&sine, &sine);
            close(analyzer.levels().bands[index], 0.0, 0.5);
        }
    }

    #[test]
    fn spectrogram_tracks_off_bin_sine_and_reassignment_sharpens_it() {
        let n = 2048;
        let frequency = 60.23 * RATE as f64 / n as f64;
        let sine = tone(RATE, n, frequency, 0.1, 0.0);
        let invert: Vec<_> = sine.iter().map(|&x| -x).collect();
        let mut analyzer = Analyzer::new(RATE as f64);
        analyzer.process_spectrum(&sine, &invert);
        let mut plain = [FLOOR; 257];
        let mut sharp = [FLOOR; 257];
        let (f_min, f_max): (f64, f64) = (1000.0, 2000.0);
        analyzer.column(0, n, false, f_min, f_max, &mut plain);
        analyzer.column(3, n, true, f_min, f_max, &mut sharp);
        let peak = |rows: &[f32]| {
            rows.iter()
                .enumerate()
                .max_by(|a, b| a.1.total_cmp(b.1))
                .map(|(i, &v)| (i, v))
                .unwrap()
        };
        let row = |frequency: f64| {
            ((frequency / f_min).ln() / (f_max / f_min).ln() * 256.0).round() as usize
        };
        assert_eq!(peak(&plain).0, row(60.0 * RATE as f64 / n as f64));
        assert_eq!(peak(&sharp).0, row(frequency));
        close(peak(&plain).1, -20.0, 0.5);
        close(peak(&sharp).1, -20.0, 0.5);
        let width = |rows: &[f32]| rows.iter().filter(|&&v| v > -32.0).count();
        assert!(width(&sharp) < width(&plain));
        analyzer.column(1, n, true, f_min, f_max, &mut plain);
        assert_eq!(plain, sharp);
        analyzer.column(2, n, true, f_min, f_max, &mut sharp);
        assert_eq!(sharp, [FLOOR; 257]);
    }

    #[test]
    fn peak_release_and_hold_are_timed_in_samples() {
        let mut analyzer = Analyzer::new(RATE as f64);
        analyzer.set(Settings {
            hold_seconds: 0.25,
            ..Settings::default()
        });
        let zero = vec![0.0; RATE / 4];
        analyzer.process(&[0.5], &[1.0]);
        analyzer.process(&zero, &zero);
        let levels = analyzer.levels();
        close(levels.peak[0], -11.0206, 0.0001);
        close(levels.peak[1], -5.0, 0.0001);
        close(levels.peak_hold[0], -6.0206, 0.0001);
        close(levels.peak_hold[1], 0.0, 0.0001);
        analyzer.process(&zero, &zero);
        let levels = analyzer.levels();
        close(levels.peak[1], -10.0, 0.0001);
        close(levels.peak_hold[1], -5.0, 0.0001);

        analyzer.reset();
        let sine = tone(RATE, RATE, 1000.0, 1.0, 0.0);
        analyzer.process(&sine, &sine);
        let held = analyzer.levels().band_peaks[17];
        analyzer.process(&zero[..RATE / 8], &zero[..RATE / 8]);
        assert!(analyzer.levels().bands[17] < held - 3.0);
        close(analyzer.levels().band_peaks[17], held, 0.05);
        analyzer.process(&zero, &zero);
        close(analyzer.levels().band_peaks[17], held - 2.5, 0.1);
    }

    #[test]
    fn true_peak_recovers_inter_sample_peaks() {
        for rate in [RATE, 96_000] {
            let mut analyzer = Analyzer::new(rate as f64);
            let sine = tone(rate, rate / 20, rate as f64 / 4.0, 0.5, PI / 4.0);
            let zero = vec![0.0; sine.len()];
            analyzer.process(&sine, &zero);
            let levels = analyzer.levels();
            assert!((-6.4..=-5.8).contains(&levels.true_peak[0]), "{:?}", levels.true_peak);
            close(levels.peak[0], -9.03, 0.1);
            assert_eq!(levels.true_peak[1], FLOOR);

            analyzer.reset_loudness();
            let reset = analyzer.levels();
            assert_eq!(reset.true_peak, [FLOOR; 2]);
            assert_eq!(reset.peak_hold, levels.peak_hold);
            // Do not republish delayed peaks from before the reset.
            analyzer.process(&zero[..TRUE_PEAK_DELAY], &zero[..TRUE_PEAK_DELAY]);
            assert_eq!(analyzer.levels().true_peak, [FLOOR; 2]);

            analyzer.reset();
            let sine = tone(rate, sine.len(), 1000.0, 0.5, 0.0);
            analyzer.process(&zero, &sine);
            let levels = analyzer.levels();
            assert_eq!(levels.true_peak[0], FLOOR);
            close(levels.true_peak[1], levels.peak_hold[1], 0.1);
            close(levels.true_peak[1], -6.02, 0.1);
        }
    }

    #[test]
    fn true_peak_handles_impulses_and_nonfinite_samples() {
        for rate in [48_000.0, 192_000.0] {
            let mut analyzer = Analyzer::new(rate);
            analyzer.process(&[f32::NAN], &[f32::NEG_INFINITY]);
            assert_eq!(analyzer.levels().true_peak, [FLOOR; 2]);
            analyzer.process(&[0.75], &[0.25]);
            let zero = [0.0; TRUE_PEAK_TAPS];
            analyzer.process(&zero, &zero);
            let [left, right] = analyzer.levels().true_peak;
            close(left, -2.50, 0.1);
            close(right, -12.04, 0.1);
        }
    }

    #[test]
    fn uneven_blocks_and_reset_preserve_stream_semantics() {
        let left = tone(RATE, RATE * 3 + 517, 1234.0, 0.3, 0.0);
        let right = tone(RATE, left.len(), 1234.0, 0.4, 0.7);
        let mut one = Analyzer::new(RATE as f64);
        let mut many = Analyzer::new(RATE as f64);
        one.process(&left, &right);
        for (l, r) in left.chunks(127).zip(right.chunks(127)) {
            many.process(&[], &[]);
            many.process(l, r);
        }
        let a = one.levels();
        let b = many.levels();
        assert_eq!(a.peak, b.peak);
        assert_eq!(a.peak_hold, b.peak_hold);
        assert_eq!(a.rms, b.rms);
        assert_eq!(a.correlation, b.correlation);
        assert_eq!(a.bands, b.bands);
        assert_eq!(a.band_peaks, b.band_peaks);
        assert_eq!(loudness(a), loudness(b));
        assert_eq!(a.true_peak, b.true_peak);
        let mut a_column = [FLOOR; 256];
        let mut b_column = [FLOOR; 256];
        one.column(2, MAX_FFT, true, 20.0, 20_000.0, &mut a_column);
        many.column(2, MAX_FFT, true, 20.0, 20_000.0, &mut b_column);
        assert_eq!(a_column, b_column);
        many.reset();
        let b = many.levels();
        assert_eq!(b.peak, [FLOOR; 2]);
        assert_eq!(b.peak_hold, [FLOOR; 2]);
        assert_eq!(b.rms, [FLOOR; 2]);
        assert_eq!(b.correlation, 0.0);
        assert_eq!(b.bands, [FLOOR; BANDS]);
        assert_eq!(b.band_peaks, [FLOOR; BANDS]);
        assert_eq!(loudness(b), [FLOOR; 3]);
        assert_eq!(b.true_peak, [FLOOR; 2]);
        many.column(2, MAX_FFT, false, 20.0, 20_000.0, &mut b_column);
        assert_eq!(b_column, [FLOOR; 256]);
    }

    #[test]
    fn settings_can_resize_windows_without_discarding_recent_samples() {
        let mut analyzer = Analyzer::new(RATE as f64);
        analyzer.process(&[1.0; 20], &[0.5; 20]);
        analyzer.set(Settings {
            rms_seconds: 1.5,
            correlation_seconds: 1.0,
            ..Settings::default()
        });
        analyzer.process(&[0.0; 20], &[0.0; 20]);
        assert_eq!(analyzer.levels().rms, [0.0, -6.0206]);
        assert_eq!(analyzer.levels().correlation, 1.0);
        analyzer.set(Settings {
            rms_seconds: 0.0,
            correlation_seconds: 0.0,
            ..Settings::default()
        });
        assert_eq!(analyzer.levels().rms, [FLOOR; 2]);
        assert_eq!(analyzer.levels().correlation, 0.0);
    }

    #[test]
    fn invalid_rate_samples_and_fft_size_are_safe() {
        let mut rows = [0.0; 4];
        for rate in [0.0, f64::NAN, f64::INFINITY] {
            let mut analyzer = Analyzer::new(rate);
            analyzer.process(&[1.0], &[1.0]);
            assert_eq!(analyzer.levels().peak, [FLOOR; 2]);
            analyzer.column(0, 512, false, 20.0, 20_000.0, &mut rows);
            assert_eq!(rows, [FLOOR; 4]);
        }

        let mut analyzer = Analyzer::new(RATE as f64);
        analyzer.process(&[f32::NAN, f32::INFINITY], &[f32::NEG_INFINITY, 0.0]);
        let levels = analyzer.levels();
        assert_eq!(levels.peak, [FLOOR; 2]);
        assert_eq!(levels.rms, [FLOOR; 2]);
        assert_eq!(levels.bands, [FLOOR; BANDS]);
        for n in [0, 256, 513, 32768] {
            rows.fill(0.0);
            analyzer.column(0, n, true, 20.0, 20_000.0, &mut rows);
            assert_eq!(rows, [FLOOR; 4]);
        }
        analyzer.column(0, 512, true, 20.0, 20_000.0, &mut rows);
        assert_eq!(rows, [FLOOR; 4]);
    }

    #[test]
    #[ignore = "release-mode processing timing"]
    fn timing_96khz() {
        const RATE: usize = 96_000;
        let mut analyzer = Analyzer::new(RATE as f64);
        let left = tone(RATE, RATE, 1000.0, 0.5, 0.0);
        let right = tone(RATE, RATE, 3456.0, 0.3, 0.0);
        let start = Instant::now();
        for _ in 0..5 {
            for (l, r) in left.chunks(256).zip(right.chunks(256)) {
                black_box(&mut analyzer).process(black_box(l), black_box(r));
            }
        }
        let per_second = start.elapsed().as_secs_f64() / 5.0;
        println!(
            "{BANDS} bands ({} below Nyquist), {RATE} Hz stereo: {:.2} ms per second of audio ({:.1}x realtime)",
            analyzer.bands.len(),
            per_second * 1000.0,
            1.0 / per_second
        );
        black_box(analyzer.levels());
    }

    #[test]
    fn spectrogram_has_no_empty_rows_between_low_frequency_bins() {
        let mut analyzer = Analyzer::new(48_000.0);
        let mut impulse = vec![0.0f32; 8192];
        impulse[4096] = 1.0;
        analyzer.process(&impulse, &impulse);
        let mut rows = vec![0.0f32; 1024];
        analyzer.column(0, 8192, false, 20.0, 20_000.0, &mut rows);
        assert!(rows.iter().all(|&db| db > FLOOR + 1.0));
    }
}
