//! Works out who is speaking, in the background, and colours their lines.
//!
//! A line is coloured once, about a second after it starts, and keeps that
//! colour. Later speech only improves how the next lines are recognised.

use crate::models::VOICES;
use anyhow::{Context, Result};
use cuelock_core::{captions::Sentence, voices::Voices, Line, Session, SAMPLE_RATE};
use sherpa_onnx::{SpeakerEmbeddingExtractor, SpeakerEmbeddingExtractorConfig};
use std::sync::Mutex;

/// Speech needed before the first guess, and between further ones.
const GLANCE: f64 = 1.0;
/// Too short to tell anything.
const LEAST: f64 = 0.6;
/// More than this adds little, and a new voice is waiting for its colour.
const PLENTY: f64 = 3.0;

#[derive(Clone, Copy, Debug)]
pub enum Key {
    /// Part of a subtitle: file, subtitle, part.
    Line(usize, usize, usize),
    /// A sentence in live captions, by when it began.
    Said(f64),
}

impl Key {
    fn same(self, other: Key) -> bool {
        match (self, other) {
            (Key::Line(a, b, c), Key::Line(x, y, z)) => (a, b, c) == (x, y, z),
            // Times wobble a little between passes.
            (Key::Said(a), Key::Said(b)) => (a - b).abs() < 0.3,
            _ => false,
        }
    }
}

struct Stretch {
    key: Key,
    from: f64,
    to: f64,
    /// More may follow, so `to` is not the end.
    open: bool,
    tried: f64,
    done: bool,
    colour: Option<&'static str>,
}

/// What is or was just on screen, and the colours found so far.
#[derive(Default)]
pub struct Colours(Mutex<Vec<Stretch>>);

impl Colours {
    fn note(&self, key: Key, from: f64, to: f64, open: bool) {
        let mut all = self.0.lock().unwrap();
        match all.iter_mut().find(|s| s.key.same(key)) {
            Some(s) => (s.from, s.to, s.open) = (from, to, open),
            None => {
                all.retain(|s| s.to > from - 30.0);
                all.push(Stretch {
                    key,
                    from,
                    to,
                    open,
                    tried: 0.0,
                    done: false,
                    colour: None,
                });
            }
        }
    }

    pub fn note_line(&self, l: &Line) {
        if l.speech {
            self.note(Key::Line(l.key.0, l.key.1, l.key.2), l.from, l.to, false);
        }
    }

    pub fn note_sentence(&self, s: &Sentence) {
        self.note(Key::Said(s.from), s.from, s.to, s.open);
    }

    pub fn get(&self, key: Key) -> Option<&'static str> {
        self.0.lock().unwrap().iter().find(|s| s.key.same(key))?.colour
    }

    pub fn clear(&self) {
        self.0.lock().unwrap().clear();
    }
}

pub struct Listener {
    model: SpeakerEmbeddingExtractor,
    voices: Voices,
}

impl Listener {
    /// Downloads the model on first use. `go` returns false to give up.
    pub fn load(go: &mut dyn FnMut() -> bool) -> Result<Listener> {
        let path = VOICES
            .install(&mut |_, _| go())?
            .join("wespeaker_en_voxceleb_resnet34_LM.onnx");
        let model = SpeakerEmbeddingExtractor::create(&SpeakerEmbeddingExtractorConfig {
            model: Some(path.to_string_lossy().into_owned()),
            num_threads: 1,
            ..Default::default()
        })
        .context("could not load the voice model")?;
        Ok(Listener {
            model,
            voices: Voices::default(),
        })
    }

    pub fn voices(&self) -> usize {
        self.voices.count()
    }

    fn print(&self, audio: &[f32]) -> Option<Vec<f32>> {
        let rms = (audio.iter().map(|s| s * s).sum::<f32>() / audio.len() as f32).sqrt();
        if rms < 1e-3 {
            return None;
        }
        let stream = self.model.create_stream()?;
        stream.accept_waveform(SAMPLE_RATE as i32, audio);
        stream.input_finished();
        self.model.is_ready(&stream).then(|| self.model.compute(&stream))?
    }

    /// Attend to whichever stretch needs it. False if there is nothing to do.
    pub fn step(&mut self, colours: &Colours, session: &Mutex<Session>) -> bool {
        let session = session.lock().unwrap_or_else(|e| e.into_inner());
        let now = session.now();
        let mut due = None;
        for s in colours.0.lock().unwrap().iter_mut().filter(|s| !s.done) {
            let over = !s.open && s.to <= now;
            let have = s.to.min(now).min(s.from + PLENTY) - s.from;
            if over || have >= PLENTY {
                s.done = true;
                if have >= LEAST {
                    due = Some((s.key, s.from, have, true));
                    break;
                }
            } else if s.colour.is_none() && have >= s.tried + GLANCE {
                s.tried = have;
                due = Some((s.key, s.from, have, false));
                break;
            }
        }
        let Some((key, from, secs, whole)) = due else {
            return false;
        };
        let audio = session.audio(from, from + secs);
        drop(session);
        // Some of it may have scrolled away or been cut off by a pause.
        let secs = audio.len() as f64 / SAMPLE_RATE as f64;
        if secs < LEAST {
            return true;
        }
        let Some(print) = self.print(&audio) else { return true };
        let voice = match whole {
            true => self.voices.learn(&print, secs),
            false => self.voices.recognise(&print),
        };
        if let Some(v) = voice {
            if let Some(s) = colours.0.lock().unwrap().iter_mut().find(|s| s.key.same(key)) {
                if s.colour.is_none() {
                    s.colour = Some(self.voices.colour(v));
                }
            }
        }
        true
    }
}
