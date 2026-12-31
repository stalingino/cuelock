//! A clock that follows playback between speech checks.

use crate::index::DocId;

#[derive(Clone, Debug)]
pub struct Clock {
    pub doc: DocId,
    at: f64,
    time: f64,
    pub rate: f64,
    seen: Vec<(f64, f64)>,
}

/// Speeds players offer, most likely first.
pub const SPEEDS: [f64; 6] = [1.0, 1.25, 1.5, 1.75, 2.0, 0.75];
/// Files timed for another frame rate run 4% fast or slow.
const FRAME_RATES: [f64; 4] = [25.0 / 23.976, 23.976 / 25.0, 25.0 / 24.0, 24.0 / 25.0];

/// Least-squares line through (audio time, subtitle time).
struct Fit {
    slope: f64,
    /// Standard error of the slope.
    error: f64,
    rms: f64,
    mean: (f64, f64),
}

fn fit(points: &[(f64, f64)]) -> Fit {
    let n = points.len() as f64;
    let mean = points.iter().fold((0.0, 0.0), |a, s| (a.0 + s.0 / n, a.1 + s.1 / n));
    let (mut sxy, mut sxx) = (0.0, 1e-9);
    for (x, y) in points {
        sxy += (x - mean.0) * (y - mean.1);
        sxx += (x - mean.0) * (x - mean.0);
    }
    let slope = sxy / sxx;
    let rms = (points
        .iter()
        .map(|(x, y)| (y - mean.1 - slope * (x - mean.0)).powi(2))
        .sum::<f64>()
        / n)
        .sqrt();
    // Two or three lucky points must not look more certain than speech timing allows.
    Fit {
        slope,
        error: rms.max(0.25) / sxx.sqrt(),
        rms,
        mean,
    }
}

impl Clock {
    pub fn new(doc: DocId, at: f64, time: f64, rate: f64) -> Self {
        Clock {
            doc,
            at,
            time,
            rate,
            seen: vec![(at, time)],
        }
    }

    pub fn position(&self, now: f64) -> f64 {
        self.time + (now - self.at) * self.rate
    }

    /// Restart from a known position, e.g. after a pause.
    pub fn anchor(&mut self, now: f64, time: f64) {
        self.at = now;
        self.time = time;
        self.seen.clear();
    }

    /// Continue from the anchored position as of `now`.
    pub fn resume(&mut self, now: f64) {
        self.at = now;
    }

    /// Fold in a speech match that roughly agrees with the clock.
    pub fn correct(&mut self, at: f64, time: f64) {
        let error = time - self.position(at);
        // Single matches are noisy to a few tenths; trust early ones more.
        let gain = if error.abs() > 0.8 {
            1.0
        } else if self.seen.len() < 4 {
            0.6
        } else {
            0.3
        };
        self.time = self.position(at) + error * gain;
        self.at = at;
        self.seen.push((at, time));
        if self.seen.len() > 24 {
            self.seen.remove(0);
        }
        self.fit_rate(at);
    }

    /// Speech pace varies too much within one window to reveal playback speed,
    /// but positions from separate windows advance at exactly that speed.
    fn fit_rate(&mut self, now: f64) {
        let near = |x: f64, set: &[f64]| {
            set.iter()
                .copied()
                .min_by(|a, b| (a - x).abs().total_cmp(&(b - x).abs()))
                .unwrap()
        };

        // A viewer choosing 1.25x or more shows within a few checks.
        let recent = &self.seen[self.seen.partition_point(|s| s.0 < now - 17.0)..];
        if recent.len() >= 4 && now - recent[0].0 >= 7.0 {
            let f = fit(recent);
            let speed = near(f.slope, &SPEEDS);
            if (speed - self.rate).abs() > 0.15
                && (f.slope - speed).abs() < 0.11
                && (f.slope - self.rate).abs() > 3.0 * f.error
            {
                let last = recent.to_vec();
                self.set_rate(speed, f.mean, now);
                self.seen = last;
                return;
            }
        }

        // A 4% frame-rate mismatch needs a longer baseline.
        if self.seen.len() >= 8 && now - self.seen[0].0 >= 45.0 {
            let f = fit(&self.seen);
            let known = if (f.slope - near(f.slope, &SPEEDS)).abs() < 0.015 {
                near(f.slope, &SPEEDS)
            } else {
                near(f.slope, &FRAME_RATES)
            };
            let rate = if (known - f.slope).abs() < 0.01 { known } else { f.slope };
            if f.rms < 0.6 && (rate - self.rate).abs() > 0.012 && (f.slope - self.rate).abs() > 3.0 * f.error {
                self.set_rate(rate, f.mean, now);
            }
        }
    }

    fn set_rate(&mut self, rate: f64, mean: (f64, f64), now: f64) {
        self.rate = rate;
        self.time = mean.1 + rate * (now - mean.0);
        self.at = now;
    }
}
