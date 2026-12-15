//! Works out what to show at a given moment: which line, which word, how
//! far through it. Kept free of any drawing code so it can be tested.

use std::time::Instant;

use crate::lyrics::Line;

/// Our own copy of the song clock. The player reports its position about
/// ten times a second; in between we let it run on so the fill moves smoothly.
#[derive(Clone, Copy, Debug)]
pub struct Clock {
    pos_ms: f64,
    at: Instant,
    playing: bool,
}

impl Default for Clock {
    fn default() -> Self {
        Self {
            pos_ms: 0.0,
            at: Instant::now(),
            playing: false,
        }
    }
}

impl Clock {
    pub fn now_ms(&self) -> f64 {
        if self.playing {
            self.pos_ms + self.at.elapsed().as_secs_f64() * 1000.0
        } else {
            self.pos_ms
        }
    }

    pub fn playing(&self) -> bool {
        self.playing
    }

    /// Takes a fresh report from the player. Small jitter is ignored so the
    /// fill does not twitch; seeks, pauses and real drift re-sync at once.
    pub fn update(&mut self, pos_ms: f64, playing: bool) {
        let drift = (self.now_ms() - pos_ms).abs();
        if playing != self.playing || drift > 120.0 {
            *self = Self {
                pos_ms,
                at: Instant::now(),
                playing,
            };
        }
    }
}

/// Index of the line being sung at `ms`, or `None` before the first line.
pub fn line_at(lines: &[Line], ms: f64) -> Option<usize> {
    let started = lines.partition_point(|l| (l.start.as_millis() as f64) <= ms);
    started.checked_sub(1)
}

/// How much of a line to colour in.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Fill {
    /// No word has started yet.
    None,
    /// Words before `word` are done; `word` is `progress` (0..1) through.
    Word { word: usize, progress: f32 },
    /// The whole line is lit (no reliable word timings).
    Whole,
}

/// Word start times to use for a line: the real ones when the lyrics have
/// them, ones fitted to heard vocal onsets in audio mode, or `None` when the
/// line should simply light up whole.
pub fn word_starts(line: &Line, audio_on: bool, onsets: &[u64]) -> Option<Vec<u64>> {
    if line.words.is_empty() {
        return None;
    }
    let est: Vec<u64> = line
        .words
        .iter()
        .map(|w| w.start.as_millis() as u64)
        .collect();
    if line.word_synced {
        return Some(est);
    }
    if !audio_on {
        return None;
    }
    Some(snap_to_onsets(&est, line.end.as_millis() as u64, onsets))
}

/// Fits estimated word starts to vocal onsets: each word snaps to the onset
/// nearest its expected start, and later words shift by the same amount.
/// A word with no onset nearby keeps the estimate.
pub fn snap_to_onsets(est: &[u64], line_end: u64, onsets: &[u64]) -> Vec<u64> {
    let mut out = Vec::with_capacity(est.len());
    let Some(&first) = est.first() else {
        return out;
    };
    out.push(first);
    let mut shift: i64 = 0;
    for j in 1..est.len() {
        let expected = est[j] as i64 + shift;
        let next = est.get(j + 1).copied().unwrap_or(line_end) as i64;
        let span = (next - est[j - 1] as i64) / 2;
        let win = (span / 2).max(120);
        let after = out[j - 1] as i64 + 90;
        let best = onsets
            .iter()
            .map(|&o| o as i64)
            .filter(|&o| o >= after && (o - expected).abs() <= win)
            .min_by_key(|&o| (o - expected).abs());
        let t = match best {
            Some(o) => {
                shift = o - est[j] as i64;
                o
            }
            None => expected.max(after - 30),
        };
        out.push(t.max(0) as u64);
    }
    out
}

/// How far through the line we are, given its word start times.
pub fn fill(line: &Line, starts: Option<&[u64]>, ms: f64) -> Fill {
    let Some(starts) = starts else {
        return Fill::Whole;
    };
    let Some(word) = starts.iter().rposition(|&t| (t as f64) <= ms) else {
        return Fill::None;
    };
    let start = starts[word] as f64;
    let end = starts
        .get(word + 1)
        .map(|&t| t as f64)
        .unwrap_or_else(|| (line.end.as_millis() as f64).max(start + 1.0));
    let progress = ((ms - start) / (end - start).max(1.0)).clamp(0.0, 1.0) as f32;
    Fill::Word { word, progress }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lyrics::{Line, Word};
    use std::time::Duration;

    fn line(synced: bool) -> Line {
        let ms = Duration::from_millis;
        Line {
            start: ms(1000),
            end: ms(3000),
            text: "a b c d".into(),
            words: [(1000, "a "), (1500, "b "), (2000, "c "), (2500, "d")]
                .iter()
                .map(|&(t, w)| Word {
                    start: ms(t),
                    text: w.into(),
                })
                .collect(),
            word_synced: synced,
        }
    }

    #[test]
    fn snaps_words_to_onsets_and_shifts_the_rest() {
        let s = snap_to_onsets(&[1000, 1500, 2000, 2500], 3000, &[1010, 1700, 2210]);
        assert_eq!(s, [1000, 1700, 2210, 2710]);
    }

    #[test]
    fn chooses_word_timing_source() {
        assert!(word_starts(&line(true), false, &[]).is_some());
        assert!(word_starts(&line(false), false, &[]).is_none());
        assert!(word_starts(&line(false), true, &[]).is_some());
    }

    #[test]
    fn fills_by_word() {
        let l = line(true);
        let s = word_starts(&l, false, &[]).unwrap();
        assert_eq!(fill(&l, Some(&s), 900.0), Fill::None);
        assert_eq!(
            fill(&l, Some(&s), 1750.0),
            Fill::Word {
                word: 1,
                progress: 0.5
            }
        );
        assert_eq!(
            fill(&l, Some(&s), 2750.0),
            Fill::Word {
                word: 3,
                progress: 0.5
            }
        );
        assert_eq!(fill(&l, None, 1750.0), Fill::Whole);
    }
}
