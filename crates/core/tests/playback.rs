//! Simulated viewing: a scripted "player" feeds audio blocks, and a fake
//! recogniser reports what was said in each window with a quarter of the words
//! wrong. Checks where the session thinks playback is against the truth.

use cuelock_core::{Cue, Episode, Event, Session, Window, SAMPLE_RATE};

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> f64 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        ((self.0 >> 33) as f64) / (1u64 << 31) as f64
    }
}

/// Words with a natural frequency skew, so common words really are common.
fn word(r: &mut Rng) -> String {
    format!("w{}", (4000f64.powf(r.next()) - 1.0) as u32)
}

fn script(seed: u64, minutes: f64) -> Vec<Cue> {
    let mut r = Rng(seed);
    let (mut t, mut out) = (8.0, Vec::new());
    while t < minutes * 60.0 {
        let n = 3 + (r.next() * 8.0) as usize;
        let text = (0..n).map(|_| word(&mut r)).collect::<Vec<_>>().join(" ");
        let dur = text.len() as f64 / 14.0;
        out.push(Cue {
            start: t,
            end: t + dur + 0.4,
            text,
        });
        t += dur + if r.next() < 0.1 { 6.0 } else { 0.3 + r.next() * 1.5 };
    }
    out
}

struct Player<'a> {
    s: Session,
    /// (wall time, episode, media time, speed); speed 0 is paused.
    log: Vec<(f64, usize, f64, f64)>,
    eps: Vec<&'a [Cue]>,
    r: Rng,
    events: Vec<Event>,
    checks: Vec<f64>,
}

impl<'a> Player<'a> {
    fn new(eps: Vec<&'a [Cue]>) -> Self {
        Player {
            s: Session::new(),
            log: vec![],
            eps,
            r: Rng(99),
            events: vec![],
            checks: vec![],
        }
    }

    fn truth(&self, wall: f64) -> (usize, f64, f64) {
        let l = self
            .log
            .iter()
            .rev()
            .find(|l| l.0 <= wall + 1e-6)
            .unwrap_or(&self.log[0]);
        (l.1, l.2 + (wall - l.0) * l.3, l.3)
    }

    fn recognise(&mut self, w: &Window) -> Vec<(f64, String)> {
        let mut out = Vec::new();
        for i in 0..(w.samples.len() / 320) {
            let t = i as f64 * 0.02;
            let (ep, m, speed) = self.truth(w.start + t);
            for c in self.eps[ep].iter().filter(|c| c.start <= m + 0.1 && c.end > m - 0.1) {
                let dur = c.text.len() as f64 / 14.0;
                let ws: Vec<&str> = c.text.split(' ').collect();
                for (k, x) in ws.iter().enumerate() {
                    let at = c.start + dur * k as f64 / ws.len() as f64;
                    if at >= m && at < m + 0.02 * speed {
                        let said = if self.r.next() < 0.25 {
                            word(&mut self.r)
                        } else {
                            x.to_string()
                        };
                        out.push((t + (self.r.next() - 0.5) * 0.3, said));
                    }
                }
            }
        }
        out
    }

    /// Play `ep` from `media` for `secs` of wall time; returns seconds to lock.
    fn play(&mut self, ep: usize, media: f64, speed: f64, secs: f64) -> Option<f64> {
        let begin = self.s.now();
        self.log.push((begin, ep, media, speed));
        let mut locked = None;
        self.checks.clear();
        for i in 0..(secs * 10.0) as usize {
            // A microphone still picks up the room when playback stops.
            let amp = match (speed == 0.0, self.s.ambient) {
                (false, _) => 0.1,
                (true, true) => 0.002,
                (true, false) => 0.0,
            };
            let block: Vec<f32> = (0..SAMPLE_RATE / 10)
                .map(|k| if k % 2 == 0 { amp } else { -amp })
                .collect();
            let e = self.s.push_audio(&block);
            self.events.extend(e);
            if let Some(w) = self.s.next_window() {
                let words = self.recognise(&w);
                let e = self.s.heard(&w, &words);
                self.events.extend(e);
            }
            let (tep, tm, _) = self.truth(self.s.now());
            let ok = self.s.current_group() == Some(tep) && self.s.position().is_some_and(|p| (p - tm).abs() < 1.0);
            if ok && locked.is_none() {
                locked = Some(i as f64 / 10.0);
            } else if !ok && locked.is_some_and(|l| (i as f64 / 10.0 - l) < 5.0) {
                locked = None;
            }
            if locked.is_some() {
                self.checks.push(self.s.position().map_or(99.0, |p| (p - tm).abs()));
            }
        }
        locked
    }

    fn worst(&self) -> f64 {
        self.checks.iter().copied().fold(0.0, f64::max)
    }
}

fn season(p: &mut Player, eps: &[Vec<Cue>]) {
    for (i, e) in eps.iter().enumerate() {
        let g = p.s.add_group(
            format!("E{}", i + 1),
            Some(Episode {
                season: 1,
                number: i as u32 + 1,
            }),
        );
        p.s.add_file(g, e.clone());
    }
}

fn four() -> Vec<Vec<Cue>> {
    (1..=4).map(|i| script(i * 1000 + 7, 40.0)).collect()
}

#[test]
fn locks_mid_episode_without_being_told_which() {
    let eps = four();
    let mut p = Player::new(eps.iter().map(|e| &e[..]).collect());
    season(&mut p, &eps);
    let t = p.play(2, 1234.0, 1.0, 120.0).expect("never locked");
    assert!(t < 15.0, "took {t}s");
    assert!(p.worst() < 0.7, "drifted {}", p.worst());
}

#[test]
fn survives_pause_seek_and_next_episode() {
    let eps = four();
    let mut p = Player::new(eps.iter().map(|e| &e[..]).collect());
    season(&mut p, &eps);
    p.play(0, 600.0, 1.0, 60.0).expect("lock");
    p.play(0, 660.0, 0.0, 30.0);
    assert!(p.s.is_paused());
    assert!((p.s.position().unwrap() - 660.0).abs() < 0.6, "{:?}", p.s.position());
    let t = p.play(0, 660.0, 1.0, 40.0).expect("resume");
    assert!(t < 0.5, "resume should be instant, took {t}");
    let t = p.play(0, 1500.0, 1.0, 60.0).expect("seek");
    assert!(t < 16.0, "seek took {t}");
    let t = p.play(1, 0.0, 1.0, 90.0).expect("next episode");
    assert!(t < 32.0, "next episode took {t}");
    assert!(
        p.events.contains(&Event::EpisodeChanged { from: 0, to: 1 }),
        "{:?}",
        p.events
    );
}

#[test]
fn recap_belongs_to_the_new_episode() {
    let mut eps = four();
    // Episode 2 opens with 40 s of dialogue lifted from episode 1.
    let recap: Vec<Cue> = eps[0]
        .iter()
        .filter(|c| c.start >= 900.0 && c.end < 940.0)
        .map(|c| Cue {
            start: c.start - 895.0,
            end: c.end - 895.0,
            text: c.text.clone(),
        })
        .collect();
    let rest = eps[1].iter().map(|c| Cue {
        start: c.start + 45.0,
        end: c.end + 45.0,
        text: c.text.clone(),
    });
    eps[1] = recap.into_iter().chain(rest).collect();
    let mut p = Player::new(eps.iter().map(|e| &e[..]).collect());
    season(&mut p, &eps);
    p.play(0, 2300.0, 1.0, 60.0).expect("lock");
    let t = p.play(1, 0.0, 1.0, 40.0).expect("recap");
    assert!(t < 25.0, "{t}");
}

#[test]
fn follows_faster_playback() {
    let eps = four();
    let mut p = Player::new(eps.iter().map(|e| &e[..]).collect());
    season(&mut p, &eps);
    let t = p.play(1, 700.0, 1.5, 150.0).expect("lock at 1.5x");
    assert!(t < 25.0, "{t}");
    p.play(1, 925.0, 1.5, 60.0);
    assert!(p.worst() < 0.9, "{}", p.worst());
    assert!((p.s.rate().unwrap() - 1.5).abs() < 0.02);
}

#[test]
fn silence_in_the_soundtrack_is_not_fatal() {
    let eps = four();
    let mut p = Player::new(eps.iter().map(|e| &e[..]).collect());
    season(&mut p, &eps);
    p.play(0, 600.0, 1.0, 40.0).expect("lock");
    // The film itself is digitally silent for 5 s: media time moves on.
    p.log.push((p.s.now(), 0, 640.0, 1.0));
    let e = p.s.push_audio(&vec![0.0; SAMPLE_RATE * 5]);
    p.events.extend(e);
    let t = p.play(0, 645.0, 1.0, 40.0).expect("recover");
    assert!(t < 8.0, "{t}");
}

#[test]
fn never_locks_onto_unrelated_audio() {
    let eps = four();
    let other = script(424242, 40.0);
    let mut all: Vec<&[Cue]> = eps.iter().map(|e| &e[..]).collect();
    all.push(&other);
    let mut p = Player::new(all);
    season(&mut p, &eps);
    p.play(4, 60.0, 1.0, 600.0);
    assert!(
        !p.events.iter().any(|e| matches!(e, Event::Locked { .. })),
        "{:?}",
        p.events
    );
}

#[test]
fn lets_go_when_something_else_plays() {
    let eps = four();
    let other = script(777, 40.0);
    let mut all: Vec<&[Cue]> = eps.iter().map(|e| &e[..]).collect();
    all.push(&other);
    let mut p = Player::new(all);
    season(&mut p, &eps);
    p.play(0, 600.0, 1.0, 40.0).expect("lock");
    p.play(4, 100.0, 1.0, 40.0);
    assert!(p.events.contains(&Event::Lost));
    assert_eq!(p.s.subtitle(0.0), None);
}

#[test]
fn shows_the_other_language_in_step() {
    let eps = four();
    let mut p = Player::new(eps.iter().map(|e| &e[..]).collect());
    season(&mut p, &eps);
    let translated: Vec<Cue> = eps[0]
        .iter()
        .map(|c| Cue {
            start: c.start + 3.0,
            end: c.end + 3.0,
            text: format!("T {}", c.text),
        })
        .collect();
    p.s.set_display(0, translated);
    p.play(0, 600.0, 1.0, 40.0).expect("lock");
    let mut right = 0;
    let mut wrong = 0;
    for i in 0..60 {
        p.play(0, 640.0 + i as f64, 1.0, 1.0);
        let m = 641.0 + i as f64;
        if let Some(t) = p.s.subtitle(0.0) {
            let near = eps[0]
                .iter()
                .any(|c| t.contains(&c.text) && c.start - 0.8 < m && m < c.end + 3.8);
            if near {
                right += 1
            } else {
                wrong += 1
            }
        }
    }
    assert!(right > 25 && wrong == 0, "{right} right, {wrong} wrong");
}

#[test]
fn subtitles_stay_until_the_next_one_but_not_for_ever() {
    let eps = four();
    let mut p = Player::new(eps.iter().map(|e| &e[..]).collect());
    season(&mut p, &eps);
    p.play(0, 600.0, 1.0, 40.0).expect("lock");
    let (mut kept, mut replaced, mut cleared, mut m) = (0, 0, 0, 640.0);
    while m < 1000.0 {
        p.play(0, m, 1.0, 0.5);
        m += 0.5;
        let shown = p.s.subtitle(0.0).unwrap_or_default();
        let i = eps[0].partition_point(|c| c.start <= m);
        let (last, next) = (&eps[0][i - 1], &eps[0][i]);
        // Keep clear of the edges, as the position is only known to half a second.
        if m - last.start < 0.5 || next.start - m < 0.5 {
            continue;
        }
        if m > last.end + 0.5 && m < last.end + 2.5 {
            assert_eq!(shown, last.text, "at {m}");
            kept += 1;
        } else if m > last.end + 3.5 {
            assert_eq!(shown, "", "at {m}");
            cleared += 1;
        } else if m < last.end {
            assert_eq!(shown, last.text, "at {m}");
            replaced += 1;
        }
    }
    assert!(kept > 10 && replaced > 50, "{kept} {replaced} {cleared}");
}

#[test]
fn follows_a_file_timed_for_another_frame_rate() {
    let eps = four();
    let mut p = Player::new(eps.iter().map(|e| &e[..]).collect());
    season(&mut p, &eps);
    p.play(1, 300.0, 25.0 / 23.976, 180.0).expect("lock");
    assert!(p.worst() < 0.9, "{}", p.worst());
    assert!((p.s.rate().unwrap() - 1.0427).abs() < 0.01, "{:?}", p.s.rate());
}

#[test]
fn microphone_notices_a_pause_and_picks_up_again() {
    let eps = four();
    let mut p = Player::new(eps.iter().map(|e| &e[..]).collect());
    season(&mut p, &eps);
    p.s.ambient = true;
    p.play(0, 600.0, 1.0, 60.0).expect("lock");
    p.play(0, 660.0, 0.0, 40.0);
    assert_eq!(p.s.position(), None, "subtitles must not run on without the film");
    let t = p.play(0, 660.0, 1.0, 40.0).expect("resume");
    assert!(t < 15.0, "{t}");
}
