use std::f64::consts::TAU;

/// The built-in analysis exercise signal. This fills PCM buffers without opening audio I/O.
pub struct Demo {
    frame: u64,
    noise: u32,
}

impl Default for Demo {
    fn default() -> Self {
        Self {
            frame: 0,
            noise: 0x85e2_9187,
        }
    }
}

impl Demo {
    pub const RATE: u32 = 48_000;

    fn noise(&mut self) -> f64 {
        self.noise ^= self.noise << 13;
        self.noise ^= self.noise >> 17;
        self.noise ^= self.noise << 5;
        2.0 * f64::from(self.noise) / f64::from(u32::MAX) - 1.0
    }

    pub fn fill(&mut self, left: &mut [f32], right: &mut [f32]) {
        const BASS: [f64; 4] = [55.0, 55.0, 65.4, 49.0];
        const MELODY: [f64; 8] = [440.0, 523.3, 659.3, 880.0, 784.0, 659.3, 1046.5, 587.3];
        const PADS: [f64; 4] = [220.0, 277.2, 329.6, 415.3];
        for (left, right) in left.iter_mut().zip(right) {
            let t = self.frame as f64 / f64::from(Self::RATE);
            let beat = t % 0.5;
            let step = (t / 0.25) as usize;
            let kick = 0.5
                * (-9.0 * beat).exp()
                * (TAU * (48.0 * beat - 4.0 * (-30.0 * beat).exp_m1())).sin();
            let bass = 0.16 * (TAU * BASS[step / 4 % BASS.len()] * t).sin();
            let note = TAU * MELODY[step % MELODY.len()] * t;
            let pluck = 0.13 * (-7.0 * (t % 0.25)).exp();
            let hat = 0.13 * (-45.0 * (t % 0.125)).exp();
            let mut l = kick + bass;
            let mut r = l;
            for i in 1..=14 {
                let i = f64::from(i);
                let amplitude = pluck / i;
                l += amplitude * (note * i).sin();
                r += amplitude * (note * i * 1.004).sin();
            }
            for (i, pad) in PADS.into_iter().enumerate() {
                let phase = TAU * pad * t;
                l += 0.05 * (phase + (1.3 * t + i as f64).sin()).sin();
                r += 0.05 * (phase * 1.006 - (1.1 * t + i as f64).sin()).sin();
            }
            *left = (0.95 * (l + hat * self.noise()).tanh()) as f32;
            *right = (0.95 * (r + hat * self.noise()).tanh()) as f32;
            self.frame += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn demo_has_headroom_and_stereo_content_across_buffer_boundaries() {
        let mut demo = Demo::default();
        let (mut l, mut r) = ([0.0; 1024], [0.0; 1024]);
        let (mut split_l, mut split_r) = (l, r);
        let mut split = Demo::default();
        demo.fill(&mut l, &mut r);
        split.fill(&mut split_l[..63], &mut split_r[..63]);
        split.fill(&mut split_l[63..], &mut split_r[63..]);
        assert_eq!((l, r), (split_l, split_r));
        assert!(l.iter().chain(&r).all(|x| x.is_finite() && x.abs() < 0.95));
        assert!(l.iter().zip(r).any(|(l, r)| (l - r).abs() > 0.1));
    }
}
