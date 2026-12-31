//! Compares caption modes on a recording: how often shown words change, how
//! late they appear, and how they differ from transcribing with full context.
//!
//!   captions <wav> <from> <seconds> <pass every> <latency>

use cuelock_core::captions::Captions;
use cuelock_engine::{
    asr::{self, Recognizer, Task},
    language,
};

fn norm(w: &str) -> String {
    cuelock_core::text::words(w).concat()
}

fn distance(a: &[String], b: &[String]) -> usize {
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, x) in a.iter().enumerate() {
        let mut diagonal = row[0];
        row[0] = i + 1;
        for (j, y) in b.iter().enumerate() {
            let next = (diagonal + (x != y) as usize).min(row[j] + 1).min(row[j + 1] + 1);
            diagonal = std::mem::replace(&mut row[j + 1], next);
        }
    }
    row[b.len()]
}

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let n = |i: usize| a[i].parse::<f64>().unwrap();
    let (from, secs, every, latency) = (n(1), n(2), n(3), n(4));
    let en = language::find("en").unwrap();
    let dir = asr::model_for(en, &Task::Transcribe).install(&mut |_, _| true).unwrap();
    let rec = Recognizer::load(&dir, en, Task::Transcribe).unwrap();
    let wav = sherpa_onnx::Wave::read(&a[0]).unwrap();
    let at = |t: f64| ((t * 16_000.0) as usize).min(wav.samples().len());

    let mut steady = Captions::default();
    let (mut settled, mut delays): (Vec<String>, Vec<f64>) = Default::default();
    let (mut fast_before, mut fast_changes, mut fast_words): (Vec<(f64, String)>, usize, usize) = Default::default();
    let mut end = 3.0;
    while end <= secs {
        let start = (end - 12.0f64).max(0.0);
        let words: Vec<(f64, String)> = rec
            .words(&wav.samples()[at(from + start)..at(from + end)])
            .into_iter()
            .map(|(t, w)| (start + t, w))
            .collect();
        for (t, w) in steady.hear(&words, end) {
            settled.push(norm(&w));
            delays.push(end + latency - t);
        }
        // A word on screen that is replaced by another at the same moment.
        for (t, w) in &fast_before {
            let now = words.iter().min_by(|x, y| (x.0 - t).abs().total_cmp(&(y.0 - t).abs()));
            if now.is_some_and(|x| (x.0 - t).abs() < 0.3 && norm(&x.1) != norm(w)) {
                fast_changes += 1;
            }
        }
        fast_words += words.iter().filter(|w| w.0 > end - every).count();
        fast_before = words[words.len().saturating_sub(14)..].to_vec();
        end += every;
    }
    let upto = end - every - 4.0;
    // Best available answer: long stretches with context on both sides.
    let mut full = Vec::new();
    let mut t = 0.0;
    while t < secs {
        let (a, b) = ((t - 5.0f64).max(0.0), (t + 25.0).min(secs));
        let hi = (t + 20.0).min(secs);
        full.extend(
            rec.words(&wav.samples()[at(from + a)..at(from + b)])
                .into_iter()
                .filter(|w| a + w.0 >= t && a + w.0 < hi && a + w.0 < upto)
                .map(|w| norm(&w.1)),
        );
        t = hi;
    }
    delays.sort_by(f64::total_cmp);
    let cut = settled.len().min(full.len() + 3);
    println!(
        "pass every {every}s: steady {} words, delay median {:.1}s 95% {:.1}s, {:.1}% differ from full context, 0 rewrites; fast: {fast_changes} rewrites in {fast_words} words",
        settled.len(), delays[delays.len() / 2], delays[delays.len() * 95 / 100],
        100.0 * distance(&settled[..cut], &full) as f64 / full.len() as f64,
    );
}
