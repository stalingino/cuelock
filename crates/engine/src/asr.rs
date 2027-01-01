//! Speech to timed words.

use crate::{language::Language, models};
use anyhow::{anyhow, Result};
use sherpa_onnx::{OfflineRecognizer, OfflineRecognizerConfig};
use std::path::Path;

pub enum Task {
    /// Write down what is said.
    Transcribe,
    /// Render it in English, to match against English subtitles.
    Translate,
}

pub struct Recognizer {
    inner: OfflineRecognizer,
    /// Parakeet sometimes returns nothing for clear speech: the English model
    /// rarely, the multilingual one often.
    flaky: bool,
}

pub fn model_for(lang: &Language, task: &Task) -> &'static models::Model {
    match task {
        Task::Transcribe if lang.code == "en" => &models::PARAKEET_ENGLISH,
        Task::Transcribe if lang.parakeet => &models::PARAKEET,
        _ => &models::WHISPER,
    }
}

impl Recognizer {
    pub fn load(dir: &Path, lang: &Language, task: Task) -> Result<Self> {
        let file = |n: &str| Some(dir.join(n).to_string_lossy().into_owned());
        let mut c = OfflineRecognizerConfig::default();
        let m = &mut c.model_config;
        // Leave cores for the video player.
        m.num_threads = std::thread::available_parallelism().map_or(2, |n| (n.get() / 2).clamp(1, 4)) as i32;
        m.provider = Some("cpu".into());
        let model = model_for(lang, &task).name;
        if model != models::WHISPER.name {
            m.transducer.encoder = file("encoder.int8.onnx");
            m.transducer.decoder = file("decoder.int8.onnx");
            m.transducer.joiner = file("joiner.int8.onnx");
            m.tokens = file("tokens.txt");
            m.model_type = Some("nemo_transducer".into());
        } else {
            m.whisper.encoder = file("small-encoder.int8.onnx");
            m.whisper.decoder = file("small-decoder.int8.onnx");
            m.whisper.language = Some(lang.code.into());
            m.whisper.task = Some(
                if matches!(task, Task::Translate) {
                    "translate"
                } else {
                    "transcribe"
                }
                .into(),
            );
            m.whisper.enable_segment_timestamps = true;
            m.tokens = file("small-tokens.txt");
        }
        let inner = OfflineRecognizer::create(&c).ok_or_else(|| anyhow!("the speech model could not be loaded"))?;
        Ok(Recognizer {
            inner,
            flaky: model != models::WHISPER.name,
        })
    }

    /// Words in `samples` (16 kHz mono) with their start times in seconds.
    pub fn words(&self, samples: &[f32]) -> Vec<(f64, String)> {
        let words = self.pass(samples);
        if !self.flaky || !words.is_empty() {
            return words;
        }
        // Any small change to the input usually gets through. Shorter is cheaper.
        let pad = vec![0.0; 8_000];
        for skip in [samples.len() / 3, samples.len() / 2] {
            let words = self.pass(&[&pad, &samples[skip..], &pad].concat());
            if !words.is_empty() {
                let shift = skip as f64 / 16_000.0 - 0.5;
                return words.into_iter().map(|(t, w)| ((t + shift).max(0.0), w)).collect();
            }
        }
        words
    }

    fn pass(&self, samples: &[f32]) -> Vec<(f64, String)> {
        let stream = self.inner.create_stream();
        // Fast talkers exceed Whisper's default budget; other models ignore this.
        stream.set_option("max_tokens_per_second", "14");
        stream.accept_waveform(16_000, samples);
        self.inner.decode(&stream);
        let Some(r) = stream.get_result() else {
            return Vec::new();
        };
        let length = samples.len() as f64 / 16_000.0;
        match r.timestamps {
            Some(ts) if ts.len() == r.tokens.len() && !ts.is_empty() => join_tokens(&r.tokens, &ts),
            _ => spread(&r.text, length),
        }
    }
}

/// Subword tokens mark the start of a word with a space or "▁".
fn join_tokens(tokens: &[String], ts: &[f32]) -> Vec<(f64, String)> {
    let mut out: Vec<(f64, String)> = Vec::new();
    for (tok, t) in tokens.iter().zip(ts) {
        let piece = tok.replace('▁', " ");
        if piece.starts_with(' ') || out.is_empty() {
            out.push((*t as f64, piece.trim_start().to_string()));
        } else if let Some(last) = out.last_mut() {
            last.1.push_str(&piece);
        }
    }
    out
}

/// Without timings, assume an even pace.
fn spread(text: &str, length: f64) -> Vec<(f64, String)> {
    let total = text.chars().count().max(1) as f64;
    let mut seen = 0;
    text.split_inclusive(char::is_whitespace)
        .map(|w| {
            let t = length * seen as f64 / total;
            seen += w.chars().count();
            (t, w.trim().to_string())
        })
        .filter(|w| !w.1.is_empty())
        .collect()
}
