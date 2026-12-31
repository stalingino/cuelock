//! Tells voices apart by their fingerprints, and gives each a colour.
//!
//! The number of voices is open. The colours are few enough to stay distinct,
//! so when they run out, the voice unheard for longest gives its colour up.

/// Light enough to read over video, and all distinct from the plain white and
/// yellow used when the speaker is unknown.
pub const COLOURS: [&str; 8] = [
    "#7cc8ff", "#ffa261", "#8fe37a", "#ff94cf", "#b7a2ff", "#4fe0cb", "#ff8078", "#d3ee5c",
];
/// Fingerprints at least this similar belong to one voice. Chosen on nine
/// labelled TV recordings and checked on nine others.
const SAME: f32 = 0.4;
/// Less speech than this is too little to introduce a new voice, in seconds.
const ENOUGH: f64 = 1.2;
/// More voices than any film has speaking parts worth telling apart.
const MOST: usize = 64;

struct Voice {
    /// Sum of fingerprints, weighted by how much speech each came from.
    sum: Vec<f32>,
    colour: Option<usize>,
    /// When it was last given its colour, in turns.
    turn: u64,
}

#[derive(Default)]
pub struct Voices {
    known: Vec<Voice>,
    turn: u64,
}

fn normal(v: &[f32]) -> Vec<f32> {
    let n = v.iter().map(|x| x * x).sum::<f32>().sqrt().max(1e-9);
    v.iter().map(|x| x / n).collect()
}

impl Voices {
    pub fn count(&self) -> usize {
        self.known.len()
    }

    fn closest(&self, print: &[f32]) -> Option<(usize, f32)> {
        self.known
            .iter()
            .map(|v| normal(&v.sum).iter().zip(print).map(|(a, b)| a * b).sum())
            .enumerate()
            .max_by(|a: &(usize, f32), b| a.1.total_cmp(&b.1))
    }

    /// Whose voice this is, if it was heard before.
    pub fn recognise(&self, print: &[f32]) -> Option<usize> {
        self.closest(&normal(print)).filter(|c| c.1 >= SAME).map(|c| c.0)
    }

    /// Like `recognise`, but remembers the voice too.
    pub fn learn(&mut self, print: &[f32], seconds: f64) -> Option<usize> {
        let print = normal(print);
        let weighted = print.iter().map(|x| x * seconds.min(3.0) as f32);
        match self.closest(&print) {
            Some((i, s)) if s >= SAME || (self.known.len() >= MOST && seconds >= ENOUGH) => {
                if s >= SAME {
                    self.known[i].sum.iter_mut().zip(weighted).for_each(|(a, b)| *a += b);
                }
                Some(i)
            }
            _ if seconds >= ENOUGH => {
                self.known.push(Voice {
                    sum: weighted.collect(),
                    colour: None,
                    turn: 0,
                });
                Some(self.known.len() - 1)
            }
            _ => None,
        }
    }

    /// The colour for a voice that is speaking now.
    pub fn colour(&mut self, voice: usize) -> &'static str {
        self.turn += 1;
        let c = self.known[voice].colour.unwrap_or_else(|| {
            let last_used = |c: usize| self.known.iter().find(|v| v.colour == Some(c)).map_or(0, |v| v.turn);
            let c = (0..COLOURS.len()).min_by_key(|c| last_used(*c)).unwrap_or(0);
            self.known
                .iter_mut()
                .filter(|v| v.colour == Some(c))
                .for_each(|v| v.colour = None);
            c
        });
        self.known[voice].colour = Some(c);
        self.known[voice].turn = self.turn;
        COLOURS[c]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Fingerprint of person `n`, slightly off.
    fn print(n: usize, off: f32) -> Vec<f32> {
        let mut v = vec![0.0; 40];
        v[n] = 1.0;
        v[39] = off;
        v
    }

    #[test]
    fn a_returning_voice_keeps_its_colour() {
        let mut v = Voices::default();
        let a = v.learn(&print(0, 0.0), 2.0).unwrap();
        let first = v.colour(a);
        let b = v.learn(&print(1, 0.2), 2.0).unwrap();
        assert_ne!(first, v.colour(b));
        let again = v.recognise(&print(0, 0.3)).unwrap();
        assert_eq!((again, v.colour(again)), (a, first));
    }

    #[test]
    fn a_moment_of_speech_does_not_invent_a_voice() {
        let mut v = Voices::default();
        assert_eq!(v.learn(&print(0, 0.0), 0.7), None);
        v.learn(&print(1, 0.0), 2.0);
        assert_eq!(v.learn(&print(1, 0.1), 0.7), Some(0));
        assert_eq!(v.learn(&print(2, 0.1), 0.7), None);
        assert_eq!(v.count(), 1);
    }

    #[test]
    fn the_longest_silent_voice_gives_up_its_colour() {
        let mut v = Voices::default();
        let ids: Vec<usize> = (0..COLOURS.len())
            .map(|n| v.learn(&print(n, 0.0), 2.0).unwrap())
            .collect();
        let colours: Vec<_> = ids.iter().map(|i| v.colour(*i)).collect();
        let mut distinct = colours.clone();
        distinct.sort();
        distinct.dedup();
        assert_eq!(distinct.len(), COLOURS.len());
        v.colour(ids[0]); // Speaks again, so the second is now the quietest.
        let extra = v.learn(&print(20, 0.0), 2.0).unwrap();
        assert_eq!(v.colour(extra), colours[1]);
        assert_eq!(v.colour(ids[0]), colours[0]);
        // The second voice is still known, and takes over from the third.
        assert_eq!(v.recognise(&print(1, 0.0)), Some(ids[1]));
        assert_eq!(v.colour(ids[1]), colours[2]);
    }
}
