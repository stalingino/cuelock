//! Measures sync against a known truth. Plays pieces of recordings in virtual
//! time through the real recogniser and reports time to sync and error.
//!
//!   replay <spoken> <transcribe|translate> <latency> <sub.srt,...> <clip>...
//!   clip = <wav>@<from>+<seconds>[=<episode index>]   or   pause+<seconds>

use cuelock_core::{Session, Window};
use cuelock_engine::{
    asr::{self, Recognizer, Task},
    language, subtitles,
};
use std::time::Instant;

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let lang = language::find(&a[0]).unwrap();
    let task = || {
        if a[1] == "translate" {
            Task::Translate
        } else {
            Task::Transcribe
        }
    };
    let latency: f64 = a[2].parse().unwrap();
    let dir = asr::model_for(lang, &task()).install(&mut |_, _| true).unwrap();
    let rec = Recognizer::load(&dir, lang, task()).unwrap();
    let mut s = Session::new();
    s.cautious = a[1] == "translate";
    for f in a[3].split(',') {
        let (name, ep, cues) = subtitles::read_file(f.as_ref()).unwrap();
        let g = s.add_group(name, ep);
        s.add_file(g, cues);
    }
    let verbose = std::env::var("V").is_ok();
    let (mut spent, mut runs, mut audio) = (0.0, 0, 0.0);
    let mut all: Vec<f64> = Vec::new();
    let mut inflight: Option<(f64, Window, Vec<(f64, String)>)> = None;
    for clip in &a[4..] {
        let (what, secs) = clip.rsplit_once('+').unwrap();
        let (secs, expect) = secs
            .split_once('=')
            .map_or((secs, None), |(s, e)| (s, e.parse::<usize>().ok()));
        let secs: f64 = secs.parse().unwrap();
        let (samples, from) = match what.split_once('@') {
            Some((wav, from)) => {
                let from: f64 = from.parse().unwrap();
                let w = sherpa_onnx::Wave::read(wav).unwrap();
                let i = (from * 16000.0) as usize;
                (
                    w.samples()[i..(i + (secs * 16000.0) as usize).min(w.samples().len())].to_vec(),
                    from,
                )
            }
            None => (vec![0.0; (secs * 16000.0) as usize], 0.0),
        };
        let begin = s.now();
        let (mut synced, mut errors, mut wrong) = (None, Vec::new(), 0);
        for b in samples.chunks(800) {
            for e in s.push_audio(b) {
                if verbose {
                    println!("    {:7.1} {e:?}", s.now())
                }
            }
            if inflight.as_ref().is_some_and(|f| f.0 <= s.now()) {
                let (_, w, words) = inflight.take().unwrap();
                let ev = s.heard(&w, &words);
                if verbose {
                    println!(
                        "    {:7.1} err {:.2} rate {:.3} {} {ev:?}",
                        s.now(),
                        s.position().map_or(99.0, |p| p - (from + s.now() - begin)),
                        s.rate().unwrap_or(0.0),
                        words.iter().map(|w| w.1.as_str()).collect::<Vec<_>>().join(" ")
                    );
                }
            }
            if inflight.is_none() {
                if let Some(w) = s.next_window() {
                    let t = Instant::now();
                    let words = rec.words(&w.samples);
                    spent += t.elapsed().as_secs_f64();
                    audio += w.samples.len() as f64 / 16000.0;
                    runs += 1;
                    inflight = Some((s.now() + latency, w, words));
                }
            }
            let truth = from + s.now() - begin;
            match (s.position(), s.current_group()) {
                (Some(p), g) if expect.is_none_or(|e| g == Some(e)) && (p - truth).abs() < 1.5 => {
                    synced.get_or_insert(s.now() - begin);
                    errors.push((p - truth).abs());
                }
                (Some(_), _) if synced.is_some() || expect.is_none() => wrong += 1,
                _ => {}
            }
        }
        if what == "pause" {
            println!("{clip:<34} paused={}", s.is_paused());
            continue;
        }
        errors.sort_by(f64::total_cmp);
        let q = |p: f64| {
            errors
                .get((errors.len() as f64 * p) as usize)
                .copied()
                .unwrap_or(f64::NAN)
        };
        println!(
            "{:<34} synced after {:>5}  median error {:.2}s  95% {:.2}s  off-sync {:.1}s",
            clip.rsplit('/').next().unwrap(),
            synced.map_or("never".into(), |t| format!("{t:.1}s")),
            q(0.5),
            q(0.95),
            wrong as f64 * 0.05
        );
        all.extend(errors);
    }
    all.sort_by(f64::total_cmp);
    println!(
        "speech model: {runs} runs, {:.0} ms each, {:.1}x real time",
        1000.0 * spent / runs as f64,
        audio / spent
    );
}
