//! Finds which file, and which moment in it, a handful of heard words come from.
//!
//! Every heard word votes for "subtitle time minus audio time". Wrong or missed
//! words scatter their votes; the right position collects many at one offset.

use crate::{srt::Cue, text};
use std::collections::HashMap;

pub type DocId = usize;

/// A recognised word and when it was heard, on the session's audio clock.
#[derive(Clone, Debug, PartialEq)]
pub struct Heard {
    pub t: f64,
    pub word: String,
}

#[derive(Clone, Copy)]
struct Posting {
    doc: u32,
    t: f32,
    /// Position of the word in its file, for spotting consecutive words.
    pos: u32,
    /// First word of a cue: its time is exact instead of interpolated.
    exact: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Match {
    pub doc: DocId,
    /// Subtitle time of audio time `at`.
    pub at: f64,
    pub time: f64,
    pub rate: f64,
    /// Share of the heard words (weighted by rarity) explained by this position.
    pub coverage: f64,
    pub matched: usize,
    /// Score relative to the best competing position. 1.0 means a coin toss.
    pub margin: f64,
}

/// Where playback is expected to be, used to judge a match more leniently.
#[derive(Clone, Copy, Debug)]
pub struct Prior {
    pub doc: DocId,
    pub at: f64,
    pub time: f64,
    pub rate: f64,
}

#[derive(Default)]
pub struct Index {
    postings: HashMap<String, Vec<Posting>>,
    /// Files sharing a group are versions of the same film or episode.
    groups: Vec<usize>,
    total: usize,
}

const BIN: f64 = 1.0;
/// How far a word's vote may sit from the winning offset.
const TOLERANCE: f64 = 1.2;
/// Positions closer than this are the same place, not competitors.
const SAME_PLACE: f64 = 4.0;

struct Scored {
    score: f64,
    matched: usize,
    offset: f64,
}

impl Index {
    pub fn add(&mut self, group: usize, cues: &[Cue]) -> DocId {
        let doc = self.groups.len();
        self.groups.push(group);
        let mut pos = 0u32;
        let mut words: Vec<(String, Posting)> = Vec::new();
        for cue in cues {
            let ws = text::cue_words(&cue.text);
            // Subtitles linger after the line ends; assume a natural pace.
            let chars: usize = ws.iter().map(|w| w.chars().count() + 1).sum();
            let spoken = (cue.end - cue.start).min(chars as f64 / 14.0).max(0.2);
            let mut seen = 0usize;
            for (k, w) in ws.into_iter().enumerate() {
                let t = cue.start + spoken * seen as f64 / chars.max(1) as f64;
                seen += w.chars().count() + 1;
                words.push((
                    w,
                    Posting {
                        doc: doc as u32,
                        t: t as f32,
                        pos,
                        exact: k == 0,
                    },
                ));
                pos += 1;
            }
            pos += 1;
        }
        // Overlapping cues can interleave; lookups rely on time order.
        words.sort_by(|a, b| a.1.t.total_cmp(&b.1.t));
        self.total += words.len();
        for (w, p) in words {
            self.postings.entry(w).or_default().push(p);
        }
        doc
    }

    pub fn is_empty(&self) -> bool {
        self.total == 0
    }

    pub fn group(&self, doc: DocId) -> usize {
        self.groups[doc]
    }

    fn weight(&self, word: &str) -> f64 {
        let df = self.postings.get(word).map_or(0, Vec::len) as f64;
        // Words absent from every file (misheard names, ad-libs) count a little
        // against a match, but must not outweigh the words that do agree.
        if df == 0.0 {
            return 2.0;
        }
        (1.0 + self.total as f64 / df).ln().min(9.0)
    }

    fn rescore(&self, heard: &[Heard], w: &[f64], t0: f64, doc: DocId, offset: f64, rate: f64) -> Scored {
        let mut votes: Vec<(f64, f64, u32, usize)> = Vec::new();
        for (i, h) in heard.iter().enumerate() {
            let Some(ps) = self.postings.get(&h.word) else { continue };
            let want = offset + (h.t - t0) * rate;
            // Postings are appended per file in time order.
            let from = ps.partition_point(|p| (p.doc as usize, p.t as f64) < (doc, want - TOLERANCE));
            let best = ps[from..]
                .iter()
                .take_while(|p| p.doc as usize == doc && (p.t as f64) <= want + TOLERANCE)
                .min_by(|a, b| (a.t as f64 - want).abs().total_cmp(&(b.t as f64 - want).abs()));
            if let Some(p) = best {
                let precision = if p.exact { 4.0 } else { 1.0 };
                votes.push((p.t as f64 - (h.t - t0) * rate, w[i] * precision, p.pos, i));
            }
        }
        let matched = votes.len();
        let mut sorted: Vec<(f64, f64)> = votes.iter().map(|v| (v.0, v.1)).collect();
        sorted.sort_by(|a, b| a.0.total_cmp(&b.0));
        let half = sorted.iter().map(|v| v.1).sum::<f64>() / 2.0;
        let mut acc = 0.0;
        let median = sorted
            .iter()
            .find(|v| {
                acc += v.1;
                acc >= half
            })
            .map_or(offset, |v| v.0);
        // Words far from the agreed offset count for less, which is what
        // separates the true playback speed from a nearby wrong one.
        let fit = |v: &(f64, f64, u32, usize)| 1.0 - 0.5 * (((v.0 - median).abs() - 0.35) / TOLERANCE).clamp(0.0, 1.0);
        let mut score = 0.0;
        for (k, v) in votes.iter().enumerate() {
            score += w[v.3] * fit(v);
            // Consecutive in both speech and subtitle: much stronger evidence.
            if k > 0 && votes[k - 1].3 + 1 == v.3 && v.2 > votes[k - 1].2 && v.2 - votes[k - 1].2 <= 2 {
                score += w[v.3].min(w[votes[k - 1].3]) * fit(v);
            }
        }
        Scored {
            score,
            matched,
            offset: median,
        }
    }

    fn ceiling(w: &[f64]) -> f64 {
        w.iter().sum::<f64>() + w.windows(2).map(|p| p[0].min(p[1])).sum::<f64>()
    }

    /// How well `heard` fits one expected position.
    pub fn check(&self, heard: &[Heard], p: Prior) -> Option<Match> {
        let t0 = heard.first()?.t;
        let w: Vec<f64> = heard.iter().map(|h| self.weight(&h.word)).collect();
        let base = p.time + (t0 - p.at) * p.rate;
        let s = [-1.0, 0.0, 1.0]
            .map(|d| self.rescore(heard, &w, t0, p.doc, base + d, p.rate))
            .into_iter()
            .max_by(|a, b| a.score.total_cmp(&b.score))?;
        (s.matched > 0).then(|| Match {
            doc: p.doc,
            at: t0,
            time: s.offset,
            rate: p.rate,
            coverage: (s.score / Self::ceiling(&w)).min(1.0),
            matched: s.matched,
            margin: 1.0,
        })
    }

    /// Best position for `heard`, or `None` if nothing agrees at all.
    ///
    /// `next` is the group expected to follow the current one. A "previously
    /// on" recap exists in two episodes at once; `next` settles that tie.
    pub fn find(&self, heard: &[Heard], rates: &[f64], prior: Option<Prior>, next: Option<usize>) -> Option<Match> {
        let t0 = heard.first()?.t;
        let w: Vec<f64> = heard.iter().map(|h| self.weight(&h.word)).collect();
        let max = Self::ceiling(&w);

        let mut found: Vec<(DocId, f64, Scored)> = Vec::new();
        for &rate in rates {
            let mut bins: HashMap<(u32, i32), (f64, usize)> = HashMap::new();
            for (i, h) in heard.iter().enumerate() {
                // Very common words cost a lot of time and tell us nothing.
                if w[i] < 2.5 && heard.len() > 6 {
                    continue;
                }
                for p in self.postings.get(&h.word).into_iter().flatten() {
                    let off = p.t as f64 - (h.t - t0) * rate;
                    let bin = (off / BIN).floor() as i32;
                    for b in [bin, bin + 1] {
                        let e = bins.entry((p.doc, b)).or_insert((0.0, usize::MAX));
                        if e.1 != i {
                            *e = (e.0 + w[i], i);
                        }
                    }
                }
            }
            let mut top: Vec<_> = bins.into_iter().map(|((d, b), (s, _))| (s, d as usize, b)).collect();
            top.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)).then(a.2.cmp(&b.2)));
            top.truncate(48);
            for (_, doc, b) in top {
                let mut s = self.rescore(heard, &w, t0, doc, b as f64 * BIN, rate);
                // Prefer the first (expected) speed unless another fits better.
                if rate != rates[0] {
                    s.score *= 0.8;
                }
                found.push((doc, rate, s));
            }
        }
        if let Some(p) = prior {
            let s = self.rescore(heard, &w, t0, p.doc, p.time + (t0 - p.at) * p.rate, p.rate);
            found.push((p.doc, p.rate, s));
        }
        found.retain(|f| f.2.matched > 0);

        // Stay with the file already on screen unless another is clearly better.
        let bonus = |doc: DocId, offset: f64| match prior {
            Some(p) if p.doc == doc && (offset - (p.time + (t0 - p.at) * p.rate)).abs() < SAME_PLACE => 1.15,
            _ => 1.0,
        };
        let pick = |it: &mut dyn Iterator<Item = &(DocId, f64, Scored)>| -> Option<(DocId, f64, f64, usize, f64)> {
            it.map(|(d, r, s)| (*d, *r, s.score * bonus(*d, s.offset), s.matched, s.offset))
                .max_by(|a, b| a.2.total_cmp(&b.2).then(b.0.cmp(&a.0)))
        };
        let mut best = pick(&mut found.iter())?;
        let rivals = |best: &(DocId, f64, f64, usize, f64), skip: Option<usize>| {
            found
                .iter()
                .filter(|(d, _, s)| {
                    let g = self.group(*d);
                    Some(g) != skip
                        && (g != self.group(best.0) || (*d == best.0 && (s.offset - best.4).abs() > SAME_PLACE))
                })
                .map(|f| f.2.score)
                .fold(0.0, f64::max)
        };
        let mut rival = rivals(&best, None);
        if let Some(n) = next {
            let ng = pick(&mut found.iter().filter(|f| self.group(f.0) == n && f.2.offset < 300.0));
            if let Some(ng) = ng.filter(|x| self.group(best.0) != n && x.2 > best.2 * 0.85) {
                let recap_of = self.group(best.0);
                best = ng;
                rival = rivals(&best, Some(recap_of));
            }
        }
        Some(Match {
            doc: best.0,
            at: t0,
            time: best.4,
            rate: best.1,
            coverage: (best.2 / max).min(1.0),
            matched: best.3,
            margin: if rival > 0.0 { best.2 / rival } else { 10.0 },
        })
    }
}
