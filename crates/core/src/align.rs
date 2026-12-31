//! Lines up two subtitle files of the same episode by when lines are on screen,
//! so speech in one language can drive subtitles in another.

use crate::srt::Cue;

const STEP: f64 = 0.1;
const MAX_SHIFT: i64 = 900;

fn activity(cues: &[Cue], len: usize) -> Vec<f32> {
    let mut v = vec![0f32; len];
    for c in cues {
        let a = ((c.start / STEP) as usize).min(len);
        let b = ((c.end / STEP) as usize).clamp(a, len);
        v[a..b].fill(1.0);
    }
    let mean = v.iter().sum::<f32>() / len.max(1) as f32;
    v.iter_mut().for_each(|x| *x -= mean);
    v
}

/// Seconds to add to a time in `from` to get the time in `to`, with the
/// correlation (0 to 1) that supports it.
pub fn shift(from: &[Cue], to: &[Cue]) -> (f64, f64) {
    let end = from
        .iter()
        .chain(to)
        .map(|c| c.end)
        .fold(0.0, f64::max)
        .min(6.0 * 3600.0);
    let len = (end / STEP) as usize + 1;
    let (a, b) = (activity(from, len), activity(to, len));
    let norm = (a.iter().map(|x| x * x).sum::<f32>() * b.iter().map(|x| x * x).sum::<f32>())
        .sqrt()
        .max(1e-6);
    let score = |s: i64, stride: usize| -> f32 {
        let (i0, j0) = if s >= 0 { (0, s as usize) } else { (-s as usize, 0) };
        let n = len.saturating_sub(i0.max(j0));
        (0..n).step_by(stride).map(|k| a[i0 + k] * b[j0 + k]).sum::<f32>() * stride as f32 / norm
    };
    let coarse = (-MAX_SHIFT / 3..=MAX_SHIFT / 3)
        .map(|s| s * 3)
        .max_by(|x, y| score(*x, 4).total_cmp(&score(*y, 4)))
        .unwrap_or(0);
    let best = (coarse - 4..=coarse + 4)
        .max_by(|x, y| score(*x, 1).total_cmp(&score(*y, 1)))
        .unwrap_or(0);
    (best as f64 * STEP, score(best, 1) as f64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recovers_shift_between_translations() {
        let mut t = 0.0;
        let a: Vec<Cue> = (0..300u64)
            .map(|i| {
                t += 1.0 + (i * 7919 % 53) as f64 / 10.0;
                let start = t;
                t += 1.0 + (i * 104729 % 23) as f64 / 10.0;
                Cue {
                    start,
                    end: t,
                    text: "x".into(),
                }
            })
            .collect();
        // The other translation starts 12.4 s later and drops every sixth line.
        let b: Vec<Cue> = a
            .iter()
            .enumerate()
            .filter(|(i, _)| i % 6 != 0)
            .map(|(_, c)| Cue {
                start: c.start + 12.4,
                end: c.end + 12.5,
                text: "y".into(),
            })
            .collect();
        let (s, conf) = shift(&a, &b);
        assert!((s - 12.4).abs() <= 0.21, "{s}");
        assert!(conf > 0.6, "{conf}");
        assert!((shift(&b, &a).0 + 12.4).abs() <= 0.21);
    }
}
