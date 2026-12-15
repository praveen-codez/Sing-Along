//! A small, cheap detector for the moments a singer starts a new sound.
//!
//! It looks at the vocal frequency range of the "middle" of the stereo mix
//! (left + right), where lead vocals are almost always placed, minus the
//! "side" (left - right), where most instruments are spread. Every 10 ms it
//! compares that energy with the moments before and reports a sudden rise
//! as an onset. This costs a few multiplications per sample: far less CPU
//! than the overlay's own drawing.

use std::collections::VecDeque;

/// One analysis frame.
const HOP_SECS: f32 = 0.010;
/// Ignore onsets closer together than this (no one sings 12 syllables a second).
const MIN_GAP_FRAMES: usize = 9;
/// How much history the adaptive threshold looks at.
const HISTORY_FRAMES: usize = 150;

/// Second-order filter (RBJ cookbook), used for the vocal band-pass.
#[derive(Clone, Copy)]
struct Biquad {
    b0: f32,
    b1: f32,
    b2: f32,
    a1: f32,
    a2: f32,
    z1: f32,
    z2: f32,
}

impl Biquad {
    fn new(sample_rate: f32, freq: f32, high_pass: bool) -> Self {
        let w = 2.0 * std::f32::consts::PI * freq / sample_rate;
        let (sin, cos) = w.sin_cos();
        let alpha = sin / (2.0 * std::f32::consts::FRAC_1_SQRT_2);
        let a0 = 1.0 + alpha;
        let (b0, b1, b2) = if high_pass {
            ((1.0 + cos) / 2.0, -(1.0 + cos), (1.0 + cos) / 2.0)
        } else {
            ((1.0 - cos) / 2.0, 1.0 - cos, (1.0 - cos) / 2.0)
        };
        Self {
            b0: b0 / a0,
            b1: b1 / a0,
            b2: b2 / a0,
            a1: -2.0 * cos / a0,
            a2: (1.0 - alpha) / a0,
            z1: 0.0,
            z2: 0.0,
        }
    }

    #[inline]
    fn run(&mut self, x: f32) -> f32 {
        let y = self.b0 * x + self.z1;
        self.z1 = self.b1 * x - self.a1 * y + self.z2;
        self.z2 = self.b2 * x - self.a2 * y;
        y
    }
}

/// Band-pass for the core of the singing voice (about 250 Hz - 3.5 kHz).
#[derive(Clone, Copy)]
struct VocalBand {
    hp: Biquad,
    lp: Biquad,
}

impl VocalBand {
    fn new(sample_rate: f32) -> Self {
        Self {
            hp: Biquad::new(sample_rate, 250.0, true),
            lp: Biquad::new(sample_rate, 3500.0, false),
        }
    }

    #[inline]
    fn run(&mut self, x: f32) -> f32 {
        self.lp.run(self.hp.run(x))
    }
}

pub struct OnsetDetector {
    hop: usize,
    mid: VocalBand,
    side: VocalBand,
    in_frame: usize,
    mid_energy: f32,
    side_energy: f32,
    frame: usize,
    recent_levels: VecDeque<f32>,
    flux_history: VecDeque<f32>,
    last_onset: Option<usize>,
}

impl OnsetDetector {
    pub fn new(sample_rate: u32) -> Self {
        let sr = sample_rate as f32;
        Self {
            hop: ((sr * HOP_SECS) as usize).max(1),
            mid: VocalBand::new(sr),
            side: VocalBand::new(sr),
            in_frame: 0,
            mid_energy: 0.0,
            side_energy: 0.0,
            frame: 0,
            recent_levels: VecDeque::with_capacity(4),
            flux_history: VecDeque::with_capacity(HISTORY_FRAMES),
            last_onset: None,
        }
    }

    /// Feeds one stereo sample. Returns an onset strength (roughly 0.5 - 5)
    /// when the frame that just finished starts a new vocal sound.
    #[inline]
    pub fn push(&mut self, left: f32, right: f32) -> Option<f32> {
        let m = self.mid.run((left + right) * 0.5);
        let s = self.side.run((left - right) * 0.5);
        self.mid_energy += m * m;
        self.side_energy += s * s;
        self.in_frame += 1;
        if self.in_frame < self.hop {
            return None;
        }
        let n = self.in_frame as f32;
        let (mid, side) = (self.mid_energy / n, self.side_energy / n);
        self.in_frame = 0;
        self.mid_energy = 0.0;
        self.side_energy = 0.0;
        self.frame += 1;
        self.analyse(mid, side)
    }

    fn analyse(&mut self, mid: f32, side: f32) -> Option<f32> {
        // Centre-panned vocal energy, on a log scale so loud and quiet
        // passages behave the same.
        let level = ((mid - side).max(0.0) + 1e-7).ln();
        let before = if self.recent_levels.is_empty() {
            level
        } else {
            self.recent_levels.iter().sum::<f32>() / self.recent_levels.len() as f32
        };
        if self.recent_levels.len() == 3 {
            self.recent_levels.pop_front();
        }
        self.recent_levels.push_back(level);
        let flux = (level - before).max(0.0);

        // Adaptive threshold: clearly above what is normal for this song
        // right now, and a real jump (about +80% energy) in absolute terms.
        let (mean, std) = mean_std(&self.flux_history);
        if self.flux_history.len() == HISTORY_FRAMES {
            self.flux_history.pop_front();
        }
        self.flux_history.push_back(flux);
        let silent = level < -14.0;
        let far_enough = self
            .last_onset
            .is_none_or(|f| self.frame - f >= MIN_GAP_FRAMES);
        if !silent && far_enough && flux > 0.6 && flux > mean + 1.5 * std {
            self.last_onset = Some(self.frame);
            return Some(flux);
        }
        None
    }
}

fn mean_std(v: &VecDeque<f32>) -> (f32, f32) {
    if v.is_empty() {
        return (0.0, 0.0);
    }
    let n = v.len() as f32;
    let mean = v.iter().sum::<f32>() / n;
    let var = v.iter().map(|x| (x - mean).powi(2)).sum::<f32>() / n;
    (mean, var.sqrt())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A quiet stereo pad with centred "syllables" (1 kHz bursts) at known
    /// times. The detector should find each burst close to where it starts.
    #[test]
    fn finds_centred_syllables_not_side_instruments() {
        let sr = 48_000u32;
        let bursts = [0.50f32, 0.80, 1.30, 1.55, 2.20];
        let side_hits = [1.0f32, 1.9]; // loud, but hard-panned to the left
        let mut d = OnsetDetector::new(sr);
        let mut found = vec![];
        let mut seed = 1u32;
        for i in 0..(sr as usize * 3) {
            let t = i as f32 / sr as f32;
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let noise = (seed >> 9) as f32 / (1u32 << 23) as f32 - 0.5;
            let pad = 0.02 * (2.0 * std::f32::consts::PI * 440.0 * t).sin() + 0.01 * noise;
            let voice: f32 = bursts
                .iter()
                .filter(|&&b| t >= b && t < b + 0.18)
                .map(|_| 0.3 * (2.0 * std::f32::consts::PI * 1000.0 * t).sin())
                .sum();
            let hit: f32 = side_hits
                .iter()
                .filter(|&&b| t >= b && t < b + 0.1)
                .map(|_| 0.4 * noise)
                .sum();
            if d.push(pad + voice + hit, pad + voice).is_some() {
                found.push(t);
            }
        }
        assert_eq!(found.len(), bursts.len(), "found {found:?}");
        for (f, b) in found.iter().zip(bursts) {
            assert!((f - b).abs() < 0.03, "onset {f} for burst {b}");
        }
    }
}
