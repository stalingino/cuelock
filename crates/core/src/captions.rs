//! Turns repeated, overlapping transcriptions into captions that never change
//! once shown.
//!
//! The recogniser hears a sliding window, so its last words are guesses made
//! without what follows. A word is settled when two passes in a row agree on
//! it; only settled words are shown.

use crate::text;

/// Characters in a line of subtitle.
const LINE: usize = 42;
/// Give up waiting for agreement on a word this long after it was said.
const PATIENCE: f64 = 4.0;
/// A silence this long clears the old lines.
const GAP: f64 = 2.0;
/// Word times usually wobble less than this between passes,
const WOBBLE: f64 = 0.12;
/// and never this much.
const DRIFT: f64 = 0.8;

type Word = (f64, String);

#[derive(Default)]
pub struct Captions {
    /// End of the settled part.
    until: Option<f64>,
    /// The last few settled words, to recognise them if their time drifts.
    tail: Vec<String>,
    /// The previous pass's opinion on what follows.
    guess: Vec<Word>,
    /// The last two lines, oldest first.
    lines: Vec<String>,
    last: f64,
}

fn key(w: &str) -> String {
    text::words(w).concat()
}

impl Captions {
    /// Add a pass over the audio up to `end`. `words` carry session times.
    /// Returns the words that became settled.
    pub fn hear(&mut self, words: &[Word], end: f64) -> Vec<Word> {
        let words: Vec<&Word> = words.iter().filter(|w| !key(&w.1).is_empty()).collect();
        // Pick up after the last settled word: find it by what surrounds it, as
        // its time wobbles, or by time alone if this pass heard it differently.
        let from = self.until.map_or(0, |until| {
            let same = |i: usize| {
                (0..=i)
                    .rev()
                    .zip(self.tail.iter().rev())
                    .take_while(|(i, t)| key(&words[*i].1) == **t)
                    .count()
            };
            (0..words.len())
                .filter(|&i| (words[i].0 - until).abs() < DRIFT)
                .map(|i| (same(i), i))
                .filter(|(n, _)| *n > 0)
                .max_by(|a, b| {
                    let off = |i: usize| (words[i].0 - until).abs();
                    a.0.cmp(&b.0).then(off(b.1).total_cmp(&off(a.1)))
                })
                .map_or_else(|| words.partition_point(|w| w.0 <= until + WOBBLE), |(_, i)| i + 1)
        });
        let mut fresh: Vec<Word> = words[from..].iter().map(|w| (*w).clone()).collect();

        let agreed = self
            .guess
            .iter()
            .zip(&fresh)
            .take_while(|(a, b)| key(&a.1) == key(&b.1))
            .count();
        // Whatever is old enough has had all the context it will get.
        let overdue = fresh.iter().take_while(|w| w.0 < end - PATIENCE).count();
        let settled: Vec<Word> = fresh.drain(..agreed.max(overdue)).collect();
        self.guess = fresh;
        self.settle(&settled);
        settled
    }

    pub fn is_idle(&self) -> bool {
        self.guess.is_empty()
    }

    /// The sound stopped, so no better guess is coming.
    pub fn finish(&mut self) -> Vec<Word> {
        let rest = std::mem::take(&mut self.guess);
        self.settle(&rest);
        rest
    }

    fn settle(&mut self, words: &[Word]) {
        for (t, w) in words {
            let w = w.trim();
            if t - self.last > GAP {
                self.lines.clear();
            }
            match self.lines.last_mut() {
                Some(l) if l.chars().count() + 1 + w.chars().count() <= LINE => {
                    l.push(' ');
                    l.push_str(w);
                }
                _ => self.lines.push(w.to_string()),
            }
            // Roll up: the top line leaves only when a third begins.
            if self.lines.len() > 2 {
                self.lines.remove(0);
            }
            self.last = *t;
            self.until = Some(*t);
            self.tail.push(key(w));
        }
        let extra = self.tail.len().saturating_sub(4);
        self.tail.drain(..extra);
    }

    /// What belongs on screen: settled words only.
    pub fn page(&self) -> String {
        self.lines.join("\n")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pass(s: &str, from: f64) -> Vec<Word> {
        s.split(' ')
            .enumerate()
            .map(|(i, w)| (from + i as f64 * 0.4, w.to_string()))
            .collect()
    }

    #[test]
    fn a_wrong_guess_at_the_edge_is_never_shown() {
        let mut c = Captions::default();
        c.hear(&pass("amply rewarded me for the probation", 0.0), 2.4);
        assert_eq!(c.page(), "");
        c.hear(&pass("amply rewarded me for the privation again", 0.0), 2.8);
        assert_eq!(c.page(), "amply rewarded me for the");
        c.hear(&pass("amply rewarded me for the privation, Again I thank", 0.0), 3.6);
        assert_eq!(c.page(), "amply rewarded me for the privation, Again");
    }

    #[test]
    fn shown_text_only_grows_or_rolls_up() {
        let said: Vec<String> = (0..120).map(|i| format!("word{i}")).collect();
        let mut c = Captions::default();
        let (mut before, mut all) = (String::new(), Vec::new());
        for step in 1..47 {
            let end = step as f64;
            let first = ((end - 12.0).max(0.0) / 0.4).ceil() as usize;
            let mut heard: Vec<Word> = (first..said.len())
                .filter(|i| *i as f64 * 0.4 < end)
                // Times wobble from pass to pass.
                .map(|i| {
                    (
                        i as f64 * 0.4 + if (i + step) % 3 == 0 { 0.12 } else { -0.05 },
                        said[i].clone(),
                    )
                })
                .collect();
            if let Some(w) = heard.last_mut() {
                w.1 = format!("garbled{step}");
            }
            let new = c.hear(&heard, end);
            assert!(
                new.iter().all(|w| c.page().contains(&w.1)),
                "a word settled without being shown"
            );
            all.extend(new.into_iter().map(|w| w.1));
            let now = c.page().to_string();
            let bottom = before.lines().last().unwrap_or("");
            assert!(now.starts_with(&before) || now.starts_with(bottom), "{before} -> {now}");
            before = now;
        }
        assert_eq!(all, said[..all.len()], "every word once, in order");
        assert!(all.len() > 100, "{}", all.len());
    }

    #[test]
    fn a_settled_word_heard_differently_later_is_not_repeated() {
        let mut c = Captions::default();
        for _ in 0..2 {
            c.hear(&pass("we saw the ship", 0.0), 2.0);
        }
        c.hear(&pass("we saw the sheep sail no no", 0.05), 3.0);
        c.hear(&pass("we saw the sheep sail no no no", 0.0), 3.5);
        assert_eq!(c.page(), "we saw the ship sail no no");
    }

    #[test]
    fn does_not_wait_forever_and_flushes_when_sound_stops() {
        let mut c = Captions::default();
        for i in 0..6 {
            let w = if i % 2 == 0 { "ship" } else { "sheep" };
            c.hear(&[(0.0, w.into()), (0.5, "sailed".into())], 2.0 + i as f64);
        }
        assert!(c.page().ends_with("sailed"), "{}", c.page());
        c.hear(&[(8.0, "Goodbye".into())], 8.5);
        c.finish();
        assert_eq!(c.page(), "Goodbye");
    }
}
