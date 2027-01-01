use std::mem;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use idmix_core::analysis::{Analyzer, Demo, FLOOR, Settings as MeterSettings};

use super::capture::Capture;
use super::{Frame, Settings, Tab};

const ROWS: usize = 1024;
const MAX_COLUMNS: usize = 2048;
const MAX_TRACE: usize = 32_768;

#[derive(Clone, Copy)]
pub(super) struct Config {
    pub tab: Tab,
    pub demo: bool,
    pub rate: u32,
    pub settings: Settings,
    pub gain: f32,
}

pub(super) struct Worker {
    shared: Arc<Shared>,
}

struct Shared {
    config: Mutex<Config>,
    frame: Mutex<Frame>,
    reset: AtomicBool,
    stop: AtomicBool,
}

impl Worker {
    pub fn start(config: Config, generation: u64) -> Result<Self, std::io::Error> {
        let shared = Arc::new(Shared {
            config: Mutex::new(config),
            frame: Mutex::new(Frame::new(generation)),
            reset: AtomicBool::new(false),
            stop: AtomicBool::new(false),
        });
        let state = shared.clone();
        thread::Builder::new()
            .name("idmix analysis".into())
            .spawn(move || run(&state))?;
        Ok(Self { shared })
    }

    pub fn configure(&self, next: Config) {
        *self.shared.config.lock().unwrap() = next;
    }

    pub fn take_frame(&self, frame: &mut Frame) {
        let mut next = self.shared.frame.lock().unwrap();
        // Reuse the two point buffers; no drawing or DSP with the mutex held.
        frame.trace.clear();
        frame.columns.clear();
        mem::swap(&mut frame.trace, &mut next.trace);
        mem::swap(&mut frame.columns, &mut next.columns);
        frame.generation = next.generation;
        frame.rate = next.rate;
        frame.levels = next.levels;
        frame.live = next.live;
        frame.message.clone_from(&next.message);
        frame.dropped = next.dropped;
        frame.unknown_gaps = next.unknown_gaps;
        frame.over = next.over;
        frame.trace_missed = next.trace_missed;
    }

    pub fn reset(&self) {
        self.shared.reset.store(true, Ordering::Relaxed);
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Relaxed);
    }
}

fn run(shared: &Shared) {
    let mut config = *shared.config.lock().unwrap();
    let mut measurement = Measurement::new(&config);
    let mut batch = Frame::new(shared.frame.lock().unwrap().generation);
    let mut capture = None;
    let mut demo = Demo::default();
    let (mut left, mut right) = ([0.0; 1024], [0.0; 1024]);
    let mut generated = 0;
    let mut start = Instant::now();
    let mut last_input = start;
    let mut retry_at = start;
    while !shared.stop.load(Ordering::Relaxed) {
        let next = *shared.config.lock().unwrap();
        if next.demo != config.demo
            || next.rate != config.rate
            || next.settings.source != config.settings.source
        {
            capture = None;
            measurement = Measurement::new(&next);
            batch.invalidate("Waiting for audio…");
            retry_at = Instant::now();
            if next.demo != config.demo {
                demo = Demo::default();
                start = retry_at;
                generated = 0;
            }
        } else {
            measurement.configure(&config, &next, &mut batch);
        }
        config = next;
        if shared.reset.swap(false, Ordering::Relaxed) {
            measurement.meters.reset_loudness();
            batch.levels = measurement.meters.levels();
        }
        if config.demo {
            // Catch up to the PCM clock; a slow draw cannot skip an audio interval.
            let end = (start.elapsed().as_secs_f64() * f64::from(Demo::RATE)) as u64;
            while generated < end && !shared.stop.load(Ordering::Relaxed) {
                let size = (end - generated).min(left.len() as u64) as usize;
                demo.fill(&mut left[..size], &mut right[..size]);
                measurement.process(&config, &left[..size], &right[..size], &mut batch);
                generated += size as u64;
            }
        } else if config.rate == 0 {
            batch.message = Some("Connect an iD2 MK3 to analyse its inputs.".into());
        } else {
            let now = Instant::now();
            if capture.is_none() && now >= retry_at {
                last_input = now;
                retry_at = now + Duration::from_secs(1);
                match Capture::open(config.settings.source.first(), config.rate) {
                    Ok(input) => capture = Some(input),
                    Err(error) => batch.message = Some(error),
                }
            }
            if let Some(input) = &mut capture {
                let result = input.poll(|left, right, lost, unknown| {
                    if lost > 0 || unknown {
                        batch.dropped += lost;
                        batch.unknown_gaps += u64::from(unknown);
                        measurement.gap();
                    }
                    if !left.is_empty() {
                        last_input = Instant::now();
                        measurement.process(&config, left, right, &mut batch);
                    }
                });
                let error = result.err().or_else(|| {
                    (last_input.elapsed() >= Duration::from_millis(1500))
                        .then(|| "No audio arrived from the selected PipeWire inputs.".into())
                });
                if let Some(error) = error {
                    if batch.live {
                        batch.unknown_gaps += 1;
                    }
                    batch.invalidate(&error);
                    measurement = Measurement::new(&config);
                    capture = None;
                    retry_at = Instant::now() + Duration::from_secs(1);
                }
            }
        }
        let mut output = shared.frame.lock().unwrap();
        if output.generation != batch.generation {
            output.trace.clear();
            output.columns.clear();
        }
        let skip = (output.trace.len() + batch.trace.len())
            .saturating_sub(MAX_TRACE)
            .min(output.trace.len());
        output.trace.drain(..skip);
        batch.trace_missed += skip as u64;
        output.trace.append(&mut batch.trace);
        let skip = (output.columns.len() + batch.columns.len())
            .saturating_sub(MAX_COLUMNS)
            .min(output.columns.len());
        output.columns.drain(..skip);
        output.columns.append(&mut batch.columns);
        output.generation = batch.generation;
        output.levels = batch.levels;
        output.rate = batch.rate;
        output.live = batch.live;
        output.message.clone_from(&batch.message);
        output.dropped = batch.dropped;
        output.unknown_gaps = batch.unknown_gaps;
        output.over = batch.over;
        output.trace_missed = batch.trace_missed;
        drop(output);
        if capture.is_none() {
            thread::sleep(Duration::from_millis(if config.demo { 8 } else { 40 }));
        }
    }
}

struct Measurement {
    rate: f64,
    meters: Analyzer,
    spectrum: Option<Analyzer>,
    since_fft: usize,
    warmed: usize,
    until_column: f64,
    fft: [f32; ROWS],
    maximum: [f32; ROWS],
    spectra: usize,
    run: [u8; 2],
    envelope: f64,
    trace_offset: usize,
    scratch: [[f32; 4096]; 2],
}

impl Measurement {
    fn new(config: &Config) -> Self {
        let rate = f64::from(config.rate.max(1));
        let mut meters = Analyzer::new(rate);
        meters.set(meter_settings(config));
        Self {
            rate,
            meters,
            spectrum: None,
            since_fft: 0,
            warmed: 0,
            until_column: rate / config.settings.speed as f64,
            fft: [FLOOR; ROWS],
            maximum: [FLOOR; ROWS],
            spectra: 0,
            run: [0; 2],
            envelope: 1.0,
            trace_offset: 0,
            scratch: [[0.0; 4096]; 2],
        }
    }

    fn configure(&mut self, old: &Config, next: &Config, output: &mut Frame) {
        let a = &old.settings;
        let b = &next.settings;
        let tab = old.tab != next.tab;
        let decode =
            (old.tab == Tab::Vector && a.decode_ms) != (next.tab == Tab::Vector && b.decode_ms);
        let spectrum = tab
            || (next.tab == Tab::Spectroscope
                && (a.channel != b.channel
                    || a.reassign != b.reassign
                    || a.fft_size != b.fft_size
                    || a.low != b.low
                    || a.high != b.high
                    || a.speed != b.speed));
        let trace = tab
            || (next.tab == Tab::Vector
                && (decode || a.xy_mode != b.xy_mode || a.auto_gain != b.auto_gain));
        if spectrum {
            self.spectrum = None;
            self.since_fft = 0;
            self.warmed = 0;
            self.spectra = 0;
            self.until_column = self.rate / b.speed as f64;
        }
        if trace {
            self.envelope = 1.0;
            self.trace_offset = 0;
        }
        if trace || spectrum {
            output.generation += 1;
            output.trace.clear();
            output.columns.clear();
        }
        let settings = meter_settings(next);
        if settings.correlation_seconds != meter_settings(old).correlation_seconds {
            self.meters.set(settings);
        }
        if decode {
            self.meters.reset();
        }
    }

    fn gap(&mut self) {
        self.run = [0; 2];
        if let Some(spectrum) = &mut self.spectrum {
            spectrum.reset();
            self.warmed = 0;
            self.spectra = 0;
        }
    }

    fn process(&mut self, config: &Config, left: &[f32], right: &[f32], output: &mut Frame) {
        for (left, right) in left.chunks(4096).zip(right.chunks(4096)) {
            let decode = config.tab == Tab::Vector && config.settings.decode_ms;
            let [l, r] = &mut self.scratch;
            let full = if config.gain == 1.0 {
                0x7fff00 as f32 / 8_388_608.0
            } else {
                0.999
            };
            let mut peak = 0.05_f64;
            for (i, (&a, &b)) in left.iter().zip(right).enumerate() {
                let a = if a.is_finite() { a * config.gain } else { 0.0 };
                let b = if b.is_finite() { b * config.gain } else { 0.0 };
                clipping(a, full, &mut self.run[0], &mut output.over[0]);
                clipping(b, full, &mut self.run[1], &mut output.over[1]);
                [l[i], r[i]] = if decode {
                    [(a + b) * 0.5, (a - b) * 0.5]
                } else {
                    [a, b]
                };
                peak = peak.max(f64::from(l[i].abs().max(r[i].abs())));
            }
            let (left, right) = (&l[..left.len()], &r[..right.len()]);
            let s = &config.settings;
            if config.tab == Tab::Spectroscope {
                let analyzer = self
                    .spectrum
                    .get_or_insert_with(|| Analyzer::new(self.rate));
                let interval = self.rate / s.speed as f64;
                let hop = (s.fft_size / 2).min((interval as usize).max(1));
                let (low, high) = s.frequencies(self.rate);
                let mut offset = 0;
                while offset < left.len() {
                    let n = (left.len() - offset)
                        .min(hop - self.since_fft)
                        .min((self.until_column.ceil() as usize).max(1));
                    let end = offset + n;
                    analyzer.process_spectrum(&left[offset..end], &right[offset..end]);
                    offset = end;
                    self.warmed = (self.warmed + n).min(16_384);
                    self.since_fft += n;
                    self.until_column -= n as f64;
                    if self.since_fft == hop || self.until_column <= 0.0 {
                        if self.warmed >= s.fft_size {
                            analyzer.column(
                                s.channel as u32,
                                s.fft_size,
                                s.reassign,
                                low,
                                high,
                                &mut self.fft,
                            );
                            if self.spectra == 0 {
                                self.maximum.copy_from_slice(&self.fft);
                            } else {
                                for (a, b) in self.maximum.iter_mut().zip(self.fft) {
                                    *a = a.max(b);
                                }
                            }
                            self.spectra += 1;
                        }
                        self.since_fft = 0;
                    }
                    if self.until_column <= 0.0 {
                        if self.spectra > 0 {
                            if output.columns.len() == MAX_COLUMNS {
                                output.columns.remove(0);
                            }
                            output.columns.push(self.maximum.to_vec());
                        }
                        self.until_column += interval;
                        self.spectra = 0;
                    }
                }
            } else {
                self.meters.process(left, right);
                let vector = config.tab == Tab::Vector;
                let gain = if !vector || s.auto_gain {
                    let rise = if vector { s.agc_rise } else { 5.0 };
                    let blend = -(-(left.len() as f64) / (self.rate * rise)).exp_m1();
                    self.envelope = peak.max(self.envelope + (peak - self.envelope) * blend);
                    (1.0 / self.envelope) as f32
                } else {
                    1.0
                };
                // Subsample only the drawn trace, never the meters or the input-drop counter.
                let stride = ((self.rate / 8_000.0) as usize).max(1);
                let mut i = self.trace_offset;
                while i < left.len() {
                    let (l, r) = (left[i], right[i]);
                    let [x, y] = if vector && s.xy_mode {
                        [r, l]
                    } else {
                        [(l - r) * 0.5, (l + r) * 0.5]
                    };
                    if output.trace.len() < MAX_TRACE {
                        output.trace.push([x * gain, y * gain]);
                    } else {
                        output.trace_missed += 1;
                    }
                    i += stride;
                }
                self.trace_offset = i - left.len();
                output.levels = self.meters.levels();
            }
        }
        output.rate = self.rate;
        output.live = true;
        output.message = None;
    }
}

fn meter_settings(config: &Config) -> MeterSettings {
    MeterSettings {
        correlation_seconds: if config.tab == Tab::Vector {
            config.settings.phase_integration as f32
        } else {
            0.5
        },
        ..MeterSettings::default()
    }
}

fn clipping(value: f32, threshold: f32, run: &mut u8, total: &mut u64) {
    if value.abs() < threshold {
        *run = 0;
    } else if *run < 3 {
        *run += 1;
        *total += u64::from(*run == 3);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn monitor_compensation_applies_before_peak_and_aes17_rms() {
        let config = Config {
            tab: Tab::Idlyser,
            demo: false,
            rate: 48_000,
            settings: Settings::default(),
            gain: 10.0_f32.powf(6.0 / 20.0),
        };
        let mut measurement = Measurement::new(&config);
        let mut frame = Frame::new(0);
        let input: [f32; 480] = std::array::from_fn(|i| {
            10.0_f32.powf(-12.0 / 20.0) * (std::f32::consts::TAU * i as f32 / 48.0).sin()
        });
        measurement.process(&config, &input, &input, &mut frame);
        for value in [frame.levels.peak[0], frame.levels.rms[0]] {
            assert!((value + 6.0).abs() < 0.02, "{value} dBFS");
        }
        assert!((frame.levels.correlation - 1.0).abs() < 0.001);
        assert_eq!(frame.over, [0, 0]);
    }

    #[test]
    fn counts_overs_once_per_run_and_does_not_join_runs_across_a_gap() {
        let config = Config {
            tab: Tab::Idlyser,
            demo: true,
            rate: Demo::RATE,
            settings: Settings::default(),
            gain: 1.0,
        };
        let mut measurement = Measurement::new(&config);
        let mut frame = Frame::new(0);
        measurement.process(&config, &[1.0; 2], &[0.0; 2], &mut frame);
        measurement.gap();
        measurement.process(&config, &[1.0; 2], &[0.0; 2], &mut frame);
        assert_eq!(frame.over, [0, 0]);
        measurement.process(&config, &[1.0; 8], &[-1.0; 8], &mut frame);
        assert_eq!(frame.over, [1, 1]);
        measurement.process(&config, &[0.0, 1.0, 1.0, 1.0], &[1.0; 4], &mut frame);
        assert_eq!(frame.over, [2, 1]);
    }
}
