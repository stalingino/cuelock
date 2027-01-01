//! The state machine: audio in, windows out to a recogniser, heard words back
//! in, and at any moment the subtitle that belongs on screen.

use crate::{
    align,
    index::{DocId, Heard, Index, Match, Prior},
    srt::Cue,
    title::Episode,
    tracker::{Clock, SPEEDS},
};
use std::collections::{HashMap, VecDeque};

pub const SAMPLE_RATE: usize = 16_000;
const BLOCK: usize = 320;
/// Players emit exact digital silence when paused; soundtracks almost never do.
const SILENCE: f32 = 2e-4;
const PAUSE_AFTER: f64 = 1.5;
const KEEP: f64 = 12.0;
/// How far a match may be from the clock and still count as a confirmation.
const NEAR: f64 = 1.6;

/// Audio to transcribe. Hand the words back through [`Session::heard`].
#[derive(Clone, Debug)]
pub struct Window {
    pub start: f64,
    pub samples: Vec<f32>,
    epoch: u64,
}

impl Window {
    pub fn end(&self) -> f64 {
        self.start + self.samples.len() as f64 / SAMPLE_RATE as f64
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// Position found, or found again after a jump.
    Locked {
        group: usize,
        position: f64,
    },
    /// Playback moved to a different episode.
    EpisodeChanged {
        from: usize,
        to: usize,
    },
    /// The audio no longer matches any loaded subtitle.
    Lost,
    Paused,
    Resumed,
}

/// Text on screen that one person says.
#[derive(Clone, Debug, PartialEq)]
pub struct Line {
    pub text: String,
    /// File, subtitle and part, so the same line is recognised again.
    pub key: (DocId, usize, usize),
    /// When it is said, in seconds of audio received.
    pub from: f64,
    pub to: f64,
    /// False for sound effects and songs.
    pub speech: bool,
}

/// Subtitles stay this much longer, in seconds, unless the next one starts.
const LINGER: f64 = 3.0;

/// Split a subtitle where dashes mark a change of speaker.
fn speakers(text: &str) -> Vec<String> {
    let dash = |l: &str| l.starts_with(['-', '–', '—', '‐']);
    let lines: Vec<&str> = text.lines().collect();
    if lines.iter().filter(|l| dash(l)).count() == 0 || lines.len() < 2 {
        return vec![text.to_string()];
    }
    let mut parts: Vec<String> = Vec::new();
    for l in lines {
        match parts.last_mut() {
            Some(p) if !dash(l) => {
                p.push('\n');
                p.push_str(l);
            }
            _ => parts.push(l.to_string()),
        }
    }
    parts
}

/// Whether this is a song or a described sound rather than someone talking.
fn is_sound(text: &str) -> bool {
    let t = text.trim_start_matches(['-', '–', '—', '‐', ' ']).trim_end();
    t.starts_with(['♪', '♫', '#']) || (t.starts_with(['[', '(']) && t.ends_with([']', ')']))
}

struct Group {
    label: String,
    episode: Option<Episode>,
    display: Option<Vec<Cue>>,
}

struct Doc {
    group: usize,
    cues: Vec<Cue>,
}

#[derive(Default)]
pub struct Session {
    index: Index,
    docs: Vec<Doc>,
    groups: Vec<Group>,
    shifts: HashMap<DocId, f64>,

    pushed: u64,
    partial: Vec<f32>,
    audio: VecDeque<f32>,
    silent: f64,
    paused: Option<f64>,
    epoch: u64,

    clock: Option<Clock>,
    /// Position if the last "pause" was really silence in the soundtrack.
    unpaused: Option<Clock>,
    pending: Option<(f64, usize, Match)>,
    misses: u32,
    failures: u32,
    last_window: f64,
    /// User adjustment in seconds; positive shows subtitles earlier.
    pub nudge: f64,
    /// Demand more evidence, for machine-translated speech whose stock phrases
    /// can resemble the wrong scene.
    pub cautious: bool,
    /// Audio comes from a microphone. A paused film then sounds like a quiet
    /// room instead of digital silence, so missing dialogue is the only clue.
    pub ambient: bool,
    /// Hand out audio even with no subtitles loaded, for live captions.
    pub always_listen: bool,
    /// Seconds between passes while searching, if not the usual 1.5. Shorter
    /// makes captions prompter but costs more processing.
    pub search_every: Option<f64>,
    absent: u32,
}

impl Session {
    pub fn new() -> Self {
        Self::default()
    }

    // ---- subtitles ----

    pub fn add_group(&mut self, label: impl Into<String>, episode: Option<Episode>) -> usize {
        self.groups.push(Group {
            label: label.into(),
            episode,
            display: None,
        });
        self.groups.len() - 1
    }

    /// Add a subtitle file in the language being spoken.
    pub fn add_file(&mut self, group: usize, cues: Vec<Cue>) -> DocId {
        let id = self.index.add(group, &cues);
        self.docs.push(Doc { group, cues });
        id
    }

    /// Show this file instead, when the wanted language is not the spoken one.
    pub fn set_display(&mut self, group: usize, cues: Vec<Cue>) {
        self.groups[group].display = Some(cues);
        let docs = &self.docs;
        self.shifts.retain(|d, _| docs[*d].group != group);
    }

    pub fn group_count(&self) -> usize {
        self.groups.len()
    }

    pub fn label(&self, group: usize) -> &str {
        &self.groups[group].label
    }

    pub fn episode(&self, group: usize) -> Option<Episode> {
        self.groups[group].episode
    }

    fn next_group(&self, group: usize) -> Option<usize> {
        let now = self.groups[group].episode?;
        (0..self.groups.len())
            .filter(|g| self.groups[*g].episode.is_some_and(|e| e > now))
            .min_by_key(|g| self.groups[*g].episode)
    }

    // ---- audio ----

    /// Seconds of audio received so far.
    pub fn now(&self) -> f64 {
        self.pushed as f64 / SAMPLE_RATE as f64
    }

    /// Feed 16 kHz mono audio as it plays.
    pub fn push_audio(&mut self, samples: &[f32]) -> Vec<Event> {
        let mut events = Vec::new();
        self.partial.extend_from_slice(samples);
        let ready = std::mem::take(&mut self.partial);
        let mut blocks = ready.chunks_exact(BLOCK);
        for b in &mut blocks {
            self.block(b, &mut events);
        }
        self.partial = blocks.remainder().to_vec();
        events
    }

    fn block(&mut self, b: &[f32], events: &mut Vec<Event>) {
        let start = self.now();
        self.pushed += BLOCK as u64;
        if b.iter().all(|s| s.abs() < SILENCE) {
            self.silent += BLOCK as f64 / SAMPLE_RATE as f64;
            if self.paused.is_none() && self.silent >= PAUSE_AFTER {
                let since = self.now() - self.silent;
                self.paused = Some(since);
                self.audio.clear();
                self.epoch += 1;
                if let Some(c) = &mut self.clock {
                    self.unpaused = Some(c.clone());
                    let p = c.position(since);
                    c.anchor(since, p);
                }
                events.push(Event::Paused);
            }
        } else {
            self.silent = 0.0;
            if self.paused.take().is_some() {
                if let Some(c) = &mut self.clock {
                    // Pausing anchored the clock where the sound stopped.
                    c.resume(start);
                }
                self.last_window = start;
                self.pending = None;
                events.push(Event::Resumed);
            }
        }
        if self.paused.is_none() {
            self.audio.extend(b);
            let over = self.audio.len().saturating_sub((KEEP * SAMPLE_RATE as f64) as usize);
            self.audio.drain(..over);
        }
    }

    /// Recent audio between two times, as much of it as there is.
    pub fn audio(&self, from: f64, to: f64) -> Vec<f32> {
        if self.paused.is_some() {
            return Vec::new();
        }
        let at = |t: f64| {
            let back = ((self.now() - t).max(0.0) * SAMPLE_RATE as f64) as usize;
            self.audio.len().saturating_sub(back)
        };
        let (a, b) = (at(from), at(to));
        self.audio.range(a..b.max(a)).copied().collect()
    }

    /// The next stretch of audio worth transcribing, if one is due.
    pub fn next_window(&mut self) -> Option<Window> {
        if self.paused.is_some() || (self.index.is_empty() && !self.always_listen) {
            return None;
        }
        let have = self.audio.len() as f64 / SAMPLE_RATE as f64;
        let since = self.now() - self.last_window;
        let unsure = self.misses > 0 || self.unpaused.is_some();
        let (every, len, min) = match (&self.clock, unsure) {
            (None, _) => (self.search_every.unwrap_or(1.5), KEEP, 3.0),
            (Some(_), true) => (2.0, 6.0, 2.5),
            (Some(_), false) => (4.0, 8.0, 3.0),
        };
        if since < every || have < min {
            return None;
        }
        self.last_window = self.now();
        let n = ((len.min(have)) * SAMPLE_RATE as f64) as usize;
        let samples: Vec<f32> = self.audio.iter().skip(self.audio.len() - n).copied().collect();
        let rms = (samples.iter().map(|s| s * s).sum::<f32>() / n as f32).sqrt();
        if rms < 1e-3 && !(self.ambient && self.clock.is_some()) {
            return None;
        }
        Some(Window {
            start: self.now() - n as f64 / SAMPLE_RATE as f64,
            samples,
            epoch: self.epoch,
        })
    }

    // ---- recognised speech ----

    /// Report the words recognised in a window, timed from the window's start.
    pub fn heard(&mut self, window: &Window, words: &[(f64, String)]) -> Vec<Event> {
        if window.epoch != self.epoch {
            return Vec::new(); // Playback paused meanwhile; its timing is void.
        }
        let heard: Vec<Heard> = words
            .iter()
            .flat_map(|(t, w)| {
                crate::text::words(w).into_iter().map(move |word| Heard {
                    t: window.start + t,
                    word,
                })
            })
            .collect();
        let end = window.end();
        if heard.len() < 3 {
            return self.missing_dialogue(window.start, end);
        }
        self.absent = 0;

        if let Some(ev) = self.confirm(&heard) {
            return ev;
        }

        let mut rates = if self.cautious { vec![1.0] } else { SPEEDS.to_vec() };
        if let Some(c) = &self.clock {
            rates.retain(|r| (r - c.rate).abs() > 0.02);
            rates.insert(0, c.rate);
        }
        let next = self
            .clock
            .as_ref()
            .and_then(|c| self.next_group(self.docs[c.doc].group));
        let found = self.index.find(&heard, &rates, None, next);
        if let Some(m) = found {
            let (strong, fair) = if self.cautious {
                (
                    m.matched >= 8 && m.coverage >= 0.4 && m.margin >= 1.6,
                    m.matched >= 5 && m.coverage >= 0.25 && m.margin >= 1.3,
                )
            } else {
                (
                    m.matched >= 5 && m.coverage >= 0.38 && m.margin >= 1.45,
                    m.matched >= 4 && m.coverage >= 0.25 && m.margin >= 1.15,
                )
            };
            let group = self.docs[m.doc].group;
            // Two fair matches agreeing on separate stretches of audio.
            let agrees = fair
                && self.pending.as_ref().is_some_and(|(seen_until, g, p)| {
                    *g == group
                        && *seen_until <= heard[heard.len() / 2].t
                        && (p.time + (m.at - p.at) * m.rate - m.time).abs() < NEAR
                });
            if strong || agrees {
                return self.lock(m);
            }
            if fair && self.pending.as_ref().is_none_or(|p| end - p.0 > 6.0) {
                self.pending = Some((end, group, m));
            }
        }
        self.failures += 1;
        if self.clock.is_some() && heard.len() >= 5 {
            self.misses += 1;
            if self.misses >= 3 {
                self.clock = None;
                self.unpaused = None;
                self.misses = 0;
                self.failures = 0;
                return vec![Event::Lost];
            }
        }
        Vec::new()
    }

    /// Hearing nothing normally means music or a quiet scene. But with a
    /// microphone, repeatedly hearing nothing where the subtitles have plenty
    /// of dialogue means playback stopped.
    fn missing_dialogue(&mut self, from: f64, to: f64) -> Vec<Event> {
        let Some(c) = self.clock.as_ref().filter(|_| self.ambient) else {
            return Vec::new();
        };
        let (a, b) = (c.position(from), c.position(to));
        let expected: usize = self.docs[c.doc]
            .cues
            .iter()
            .filter(|q| q.start >= a && q.end <= b)
            .map(|q| crate::text::cue_words(&q.text).len())
            .sum();
        if expected < 6 {
            return Vec::new();
        }
        self.absent += 1;
        if self.absent < 2 {
            return Vec::new();
        }
        self.absent = 0;
        self.clock = None;
        self.unpaused = None;
        self.pending = None;
        vec![Event::Lost]
    }

    /// Cheap check that the words fit where the clock says we are.
    fn confirm(&mut self, heard: &[Heard]) -> Option<Vec<Event>> {
        let t0 = heard[0].t;
        let options: Vec<Clock> = self.clock.iter().chain(self.unpaused.iter()).cloned().collect();
        let mut best: Option<(Clock, Match)> = None;
        for c in options {
            let prior = Prior {
                doc: c.doc,
                at: t0,
                time: c.position(t0),
                rate: c.rate,
            };
            let Some(m) = self.index.check(heard, prior) else {
                continue;
            };
            let need = if heard.len() >= 6 { 3 } else { 2 };
            if m.matched < need || m.coverage < 0.3 || (m.time - prior.time).abs() > NEAR {
                continue;
            }
            if best.as_ref().is_none_or(|b| m.coverage > b.1.coverage * 1.1) {
                best = Some((c, m));
            }
        }
        let (mut c, m) = best?;
        c.correct(m.at, m.time);
        self.clock = Some(c);
        self.unpaused = None;
        self.pending = None;
        self.misses = 0;
        self.failures = 0;
        Some(Vec::new())
    }

    fn lock(&mut self, m: Match) -> Vec<Event> {
        let group = self.docs[m.doc].group;
        let from = self.clock.as_ref().map(|c| self.docs[c.doc].group);
        self.clock = Some(Clock::new(m.doc, m.at, m.time, m.rate));
        self.unpaused = None;
        self.pending = None;
        self.misses = 0;
        self.failures = 0;
        let mut ev = Vec::new();
        if let Some(from) = from.filter(|f| *f != group) {
            ev.push(Event::EpisodeChanged { from, to: group });
        }
        ev.push(Event::Locked {
            group,
            position: m.time + (self.now() - m.at) * m.rate,
        });
        ev
    }

    // ---- what to show ----

    pub fn is_paused(&self) -> bool {
        self.paused.is_some()
    }

    pub fn current_group(&self) -> Option<usize> {
        self.clock.as_ref().map(|c| self.docs[c.doc].group)
    }

    /// Playback speed, 1.0 being normal.
    pub fn rate(&self) -> Option<f64> {
        self.clock.as_ref().map(|c| c.rate)
    }

    /// Playback position in the matched subtitle file.
    pub fn position(&self) -> Option<f64> {
        let c = self.clock.as_ref()?;
        Some(
            c.position(
                self.paused
                    .unwrap_or(self.now() + self.partial.len() as f64 / SAMPLE_RATE as f64),
            ),
        )
    }

    /// Text that belongs on screen now. `ahead` compensates for display delay.
    pub fn subtitle(&mut self, ahead: f64) -> Option<String> {
        let lines = self.lines(ahead);
        (!lines.is_empty()).then(|| lines.into_iter().map(|l| l.text).collect::<Vec<_>>().join("\n"))
    }

    /// The same text, divided by speaker.
    pub fn lines(&mut self, ahead: f64) -> Vec<Line> {
        self.on_screen(ahead).unwrap_or_default()
    }

    fn on_screen(&mut self, ahead: f64) -> Option<Vec<Line>> {
        let Clock { doc, rate, .. } = *self.clock.as_ref()?;
        let mut p = self.position()? + self.nudge + ahead;
        let g = &self.groups[self.docs[doc].group];
        let cues = match &g.display {
            Some(d) => {
                let docs = &self.docs;
                p += *self.shifts.entry(doc).or_insert_with(|| {
                    let (s, confidence) = align::shift(&docs[doc].cues, d);
                    if confidence > 0.25 {
                        s
                    } else {
                        0.0
                    }
                });
                d
            }
            None => &self.docs[doc].cues,
        };
        let upto = cues.partition_point(|c| c.start <= p);
        let first = upto.saturating_sub(4);
        let near = &cues[first..upto];
        // Lines that overlap for a moment are sloppy timing, not two speakers.
        let replaced = |i: usize| near[i + 1..].iter().any(|n| near[i].end - n.start < 0.6);
        // Where the shown time `t` lies in the audio.
        let now = self.paused.unwrap_or(self.now());
        let heard = |t: f64| now + (t - (p - ahead)) / rate;
        let mut lines = Vec::new();
        // Nothing has followed yet, so there is time to finish reading.
        let latest = |i: usize| near[i + 1..].iter().all(|n| n.start <= near[i].start);
        let until = |i: usize| near[i].end + if latest(i) { LINGER } else { 0.0 };
        for i in (0..near.len()).filter(|&i| p < until(i) && !replaced(i)) {
            let cue = &near[i];
            let chars = cue.text.chars().count().max(1) as f64;
            // Subtitles linger after the line ends; assume a natural pace.
            let spoken = (cue.end - cue.start).min(chars / 12.0 + 0.4);
            let mut at = cue.start;
            for (n, text) in speakers(&cue.text).into_iter().enumerate() {
                let end = at + spoken * text.chars().count() as f64 / chars;
                lines.push(Line {
                    key: (doc, first + i, n),
                    from: heard(at),
                    to: heard(end),
                    speech: !is_sound(&text),
                    text,
                });
                at = end;
            }
        }
        Some(lines)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dashes_split_speakers() {
        assert_eq!(speakers("- Who's there?\n- Me."), ["- Who's there?", "- Me."]);
        assert_eq!(speakers("-Come in, sit\ndown.\n-No."), ["-Come in, sit\ndown.", "-No."]);
        assert_eq!(speakers("Who's there?\n- Me."), ["Who's there?", "- Me."]);
        assert_eq!(speakers("One long\nsentence"), ["One long\nsentence"]);
        assert_eq!(speakers("- Alone"), ["- Alone"]);
        assert!(is_sound("- [door slams]") && is_sound("♪ la la ♪"));
        assert!(!is_sound("(John) Come in."));
    }

    #[test]
    fn recent_audio_is_found_by_time() {
        let mut s = Session::new();
        let ramp: Vec<f32> = (0..20 * SAMPLE_RATE)
            .map(|i| 0.1 + i as f32 / SAMPLE_RATE as f32)
            .collect();
        s.push_audio(&ramp);
        let a = s.audio(15.0, 16.0);
        assert_eq!(a.len(), SAMPLE_RATE);
        assert!((a[0] - 15.1).abs() < 0.01, "{}", a[0]);
        assert_eq!(s.audio(0.0, 1.0).len(), 0, "too old");
        assert_eq!(s.audio(19.5, 25.0).len(), SAMPLE_RATE / 2);
    }
}
