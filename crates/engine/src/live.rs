//! Runs everything: listens, recognises, matches, fetches the next episodes
//! and reports what to show.

use crate::{
    asr::{self, Recognizer, Task},
    capture::Capture,
    language::Language,
    net::Busy,
    subtitles::{self, Title},
};
use anyhow::{bail, Context, Result};
use cuelock_core::{captions::Captions, title::resolve, Episode, Event, Session, SAMPLE_RATE};
use serde::{Deserialize, Serialize};
use sherpa_onnx::LinearResampler;
use std::{
    collections::{BTreeMap, HashSet},
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, AtomicU8, Ordering},
        mpsc::{self, Receiver, RecvTimeoutError},
        Arc, Mutex, MutexGuard,
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

/// Speech recognition shown while no subtitle matches.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
#[repr(u8)]
pub enum CaptionMode {
    Off,
    /// Words appear once settled and never change, about two seconds late.
    #[default]
    Steady,
    /// Words appear at once and get corrected.
    Fast,
}

impl CaptionMode {
    fn from_u8(n: u8) -> Self {
        [CaptionMode::Off, CaptionMode::Steady, CaptionMode::Fast][n.min(2) as usize]
    }
}

pub struct Request {
    pub title: Option<Title>,
    pub season: Option<u32>,
    pub episode: Option<u32>,
    pub files: Vec<PathBuf>,
    pub spoken: &'static Language,
    pub show: &'static Language,
    pub captions: CaptionMode,
}

#[derive(Clone, Debug, Serialize, PartialEq)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Update {
    Downloading {
        done: u64,
        total: u64,
    },
    /// Getting ready; `detail` says with what.
    Preparing {
        detail: String,
    },
    Listening {
        episodes: usize,
    },
    Synced {
        label: String,
        position: f64,
        speed: f64,
    },
    Paused,
    /// No sound is arriving at all.
    NoAudio,
    Subtitle {
        text: Option<String>,
        live: bool,
    },
    Notice {
        text: String,
    },
    Stopped {
        error: Option<String>,
    },
}

type Report = Arc<dyn Fn(Update) + Send + Sync>;

struct Shared {
    session: Mutex<Session>,
    stop: AtomicBool,
    /// The user ended it, so whatever failed on the way down is not news.
    cancelled: AtomicBool,
    no_audio: AtomicBool,
    captions: AtomicU8,
    caption: Mutex<Option<(Instant, String)>>,
    report: Report,
}

impl Shared {
    fn session(&self) -> MutexGuard<'_, Session> {
        self.session.lock().unwrap_or_else(|e| e.into_inner())
    }
    fn captions(&self) -> CaptionMode {
        CaptionMode::from_u8(self.captions.load(Ordering::Relaxed))
    }
    fn stopping(&self) -> bool {
        self.stop.load(Ordering::Relaxed)
    }
    fn pause(&self, d: Duration) {
        let until = Instant::now() + d;
        while Instant::now() < until && !self.stopping() {
            thread::sleep(Duration::from_millis(100));
        }
    }
    fn tell(&self, u: Update) {
        (self.report)(u)
    }
}

pub struct Live {
    shared: Arc<Shared>,
    main: Option<JoinHandle<()>>,
}

/// Where the sound comes from.
pub enum Source {
    /// Whatever the computer is playing.
    System,
    /// A 16 kHz mono recording, played in real time. For testing.
    Recording { samples: Vec<f32> },
    /// 16 kHz mono chunks from the host app.
    Feed {
        audio: Receiver<Vec<f32>>,
        /// Picked up from the room, so never truly silent.
        microphone: bool,
    },
}

impl Live {
    pub fn start(req: Request, source: Source, report: impl Fn(Update) + Send + Sync + 'static) -> Live {
        let shared = Arc::new(Shared {
            session: Mutex::new(Session::new()),
            stop: AtomicBool::new(false),
            cancelled: AtomicBool::new(false),
            no_audio: AtomicBool::new(false),
            captions: AtomicU8::new(req.captions as u8),
            caption: Mutex::new(None),
            report: Arc::new(report),
        });
        let s = shared.clone();
        let main = thread::spawn(move || {
            let error = run(&s, req, source)
                .err()
                .filter(|_| !s.cancelled.load(Ordering::Relaxed))
                .map(|e| format!("{e:#}"));
            s.stop.store(true, Ordering::Relaxed);
            s.tell(Update::Subtitle {
                text: None,
                live: false,
            });
            s.tell(Update::Stopped { error });
        });
        Live {
            shared,
            main: Some(main),
        }
    }

    /// Shift subtitles; positive shows them earlier. Returns the new total.
    pub fn nudge(&self, seconds: f64) -> f64 {
        let mut s = self.shared.session();
        s.nudge = ((s.nudge + seconds) * 10.0).round() / 10.0;
        s.nudge
    }

    /// Change how live captions behave, effective at once.
    pub fn set_captions(&self, mode: CaptionMode) {
        self.shared.captions.store(mode as u8, Ordering::Relaxed);
        self.shared.session().always_listen = mode != CaptionMode::Off;
        *self.shared.caption.lock().unwrap() = None;
    }

    pub fn wait(mut self) {
        if let Some(h) = self.main.take() {
            let _ = h.join();
        }
    }
}

impl Drop for Live {
    fn drop(&mut self) {
        self.shared.cancelled.store(true, Ordering::Relaxed);
        self.shared.stop.store(true, Ordering::Relaxed);
        if let Some(h) = self.main.take() {
            let _ = h.join();
        }
    }
}

/// Loads episodes into the session, a few at a time, as they become relevant.
struct Library {
    title: Option<Title>,
    spoken: &'static Language,
    show: &'static Language,
    all: Vec<Episode>,
    tried: HashSet<Option<Episode>>,
    loaded: usize,
    /// Set by the first files found; the recogniser is loaded to suit.
    translate: Option<bool>,
    warned: bool,
    /// Working ahead while already listening: slower, and without a status.
    background: bool,
}

impl Library {
    fn load(&mut self, s: &Shared, ep: Option<Episode>) -> Result<bool> {
        let Some(t) = self.title.clone() else { return Ok(false) };
        if !self.tried.insert(ep) {
            return Ok(false);
        }
        let label = ep.map_or(t.name.clone(), |e| format!("{} {e}", t.name));
        if !self.background {
            s.tell(Update::Preparing {
                detail: format!("Finding subtitles for {label}"),
            });
        }
        let files = subtitles::fetch(&t, ep, self.spoken, self.show, self.background).inspect_err(|_| {
            self.tried.remove(&ep); // Allow a retry after a network error.
        })?;
        let translate = files.spoken.is_empty();
        let cues = if translate { files.english } else { files.spoken };
        if cues.is_empty() || self.translate.is_some_and(|t| t != translate) {
            return Ok(false);
        }
        self.translate = Some(translate);
        let matched_in = if translate { "en" } else { self.spoken.code };
        if self.show.code != matched_in && files.show.is_none() && !std::mem::replace(&mut self.warned, true) {
            let name = if translate { "English" } else { self.spoken.name };
            s.tell(Update::Notice {
                text: format!("No {} subtitles for {label}, showing {name} instead", self.show.name),
            });
        }
        let mut session = s.session();
        let g = session.add_group(label, ep);
        for c in cues {
            session.add_file(g, c);
        }
        if let Some(c) = files.show {
            session.set_display(g, c);
        }
        self.loaded += 1;
        Ok(true)
    }

    fn after(&self, ep: Episode, n: usize) -> Vec<Episode> {
        self.all.iter().filter(|e| **e > ep).take(n).copied().collect()
    }
}

fn run(s: &Arc<Shared>, req: Request, source: Source) -> Result<()> {
    let mut lib = Library {
        title: req.title.clone(),
        spoken: req.spoken,
        show: req.show,
        all: Vec::new(),
        tried: HashSet::new(),
        loaded: 0,
        translate: None,
        warned: false,
        background: false,
    };

    let mut groups: BTreeMap<(Option<Episode>, String), usize> = BTreeMap::new();
    for f in &req.files {
        let (name, ep, cues) = subtitles::read_file(f)?;
        let key = (ep, if ep.is_some() { String::new() } else { name.clone() });
        let mut session = s.session();
        let g = *groups.entry(key).or_insert_with(|| session.add_group(name, ep));
        session.add_file(g, cues);
        lib.loaded += 1;
    }

    // What to load now, and what to work through in the background.
    let mut queue: Vec<Option<Episode>> = Vec::new();
    let mut near = None;
    if let Some(t) = &req.title {
        if t.series {
            lib.all = subtitles::episodes(t)?;
            let wanted: Vec<Episode> = lib
                .all
                .iter()
                .copied()
                .filter(|e| req.season.is_none_or(|x| x == e.season))
                .collect();
            let asked = req
                .season
                .zip(req.episode)
                .map(|(season, number)| Episode { season, number });
            near = asked.and_then(|a| resolve(&lib.all, a));
            match (asked, near) {
                (Some(a), Some(e)) if a != e => s.tell(Update::Notice {
                    text: format!("Episode {} counted from the start is {e}, so using that", a.number),
                }),
                (Some(a), None) => s.tell(Update::Notice {
                    text: format!("{} has no {a}, so checking every episode it could be", t.name),
                }),
                _ => {}
            }
            match near {
                Some(e) => {
                    queue.push(Some(e));
                    queue.extend(lib.after(e, 1).into_iter().map(Some));
                }
                // No such season either: go through the whole show.
                None if wanted.is_empty() => queue.extend(lib.all.iter().copied().map(Some)),
                None => queue.extend(wanted.into_iter().map(Some)),
            }
        } else {
            queue.push(None);
        }
        queue.reverse();
        while lib.loaded == 0 {
            if s.stopping() {
                return Ok(());
            }
            match queue.pop() {
                Some(ep) => match lib.load(s, ep) {
                    Ok(false) if ep.is_some() && ep == near => s.tell(Update::Notice {
                        text: format!("No subtitles found for {} {}", t.name, near.unwrap()),
                    }),
                    Ok(_) => {}
                    Err(e) => {
                        let wait = e.downcast_ref::<Busy>().map(|b| b.wait);
                        let Some(wait) = wait else { return Err(e) };
                        s.tell(Update::Preparing { detail: sentence(&e) });
                        s.pause(wait);
                        queue.push(ep);
                    }
                },
                None if s.captions() != CaptionMode::Off => {
                    s.tell(Update::Notice {
                        text: format!(
                            "{}. Showing live captions instead",
                            nothing_found(&t.name, near, req.spoken)
                        ),
                    });
                    break;
                }
                None => bail!(nothing_found(&t.name, near, req.spoken)),
            }
        }
    }
    if lib.loaded == 0 && (req.title.is_none() || s.captions() == CaptionMode::Off) {
        bail!("choose a title or a subtitle file");
    }
    s.session().always_listen = s.captions() != CaptionMode::Off;

    // With no file at all, caption in English if that is what was asked for.
    let translate = lib
        .translate
        .unwrap_or(req.show.code == "en" && req.spoken.code != "en");
    let task = || if translate { Task::Translate } else { Task::Transcribe };
    if translate && lib.loaded > 0 {
        s.session().cautious = true;
        s.tell(Update::Notice {
            text: format!(
                "No {0} subtitles exist for this, so {0} speech is translated to find its place. This is slower and may not sync.",
                req.spoken.name
            ),
        });
    }
    let model = asr::model_for(req.spoken, &task());
    if !model.is_installed() {
        s.tell(Update::Downloading {
            done: 0,
            total: model.bytes(),
        });
    }
    let mut told = Instant::now();
    let dir = model.install(&mut |done, total| {
        if told.elapsed() > Duration::from_millis(200) {
            told = Instant::now();
            s.tell(Update::Downloading { done, total });
        }
        !s.stopping()
    })?;
    s.tell(Update::Preparing {
        detail: "Loading the speech model".into(),
    });
    let recognizer = Recognizer::load(&dir, req.spoken, task())?;

    let (want_tx, want_rx) = mpsc::channel::<Vec<Episode>>();
    let listener = {
        let s = s.clone();
        let next = lib.all.clone();
        thread::spawn(move || listen(&s, &recognizer, &next, &want_tx))
    };
    let librarian = {
        let s = s.clone();
        lib.background = true;
        thread::spawn(move || stock(&s, lib, queue, near, &want_rx))
    };
    let result = play(s, source);
    s.stop.store(true, Ordering::Relaxed);
    let _ = listener.join();
    let _ = librarian.join();
    result
}

/// Fetch wanted episodes first, then the rest of the queue politely.
fn stock(
    s: &Shared,
    mut lib: Library,
    mut queue: Vec<Option<Episode>>,
    near: Option<Episode>,
    want: &Receiver<Vec<Episode>>,
) {
    let started = Instant::now();
    let mut widened = near.is_none();
    let mut hinted = false;
    let mut busy = false;
    let mut resume = Instant::now();
    while !s.stopping() {
        match want.recv_timeout(Duration::from_millis(400)) {
            Ok(eps) => queue.extend(eps.into_iter().rev().map(Some)),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }
        if !hinted && started.elapsed() > Duration::from_secs(90) {
            hinted = true;
            if s.session().current_group().is_none() && !s.no_audio.load(Ordering::Relaxed) {
                s.tell(Update::Notice {
                    text: format!("No match yet. Is the dialogue really in {}?", lib.spoken.name),
                });
            }
        }
        // The episode number may have been wrong: try the rest of the season.
        if !widened && started.elapsed() > Duration::from_secs(45) {
            widened = true;
            if s.session().current_group().is_none() {
                let season = near.map(|n| n.season);
                queue.extend(
                    lib.all
                        .iter()
                        .rev()
                        .filter(|e| Some(e.season) == season)
                        .copied()
                        .map(Some),
                );
            }
        }
        // Once synced, only the upcoming episodes matter.
        if s.session().current_group().is_some() && queue.len() > 2 {
            queue.drain(..queue.len() - 2);
        }
        if Instant::now() < resume {
            continue;
        }
        if let Some(ep) = queue.pop() {
            match lib.load(s, ep) {
                Ok(_) if std::mem::take(&mut busy) => s.tell(Update::Notice { text: String::new() }),
                Ok(_) => {}
                Err(e) => {
                    busy = true;
                    s.tell(Update::Notice { text: sentence(&e) });
                    let wait = e.downcast_ref::<Busy>().map_or(Duration::from_secs(15), |b| b.wait);
                    resume = Instant::now() + wait;
                    queue.push(ep);
                }
            }
            announce(s);
        }
    }
}

fn nothing_found(title: &str, ep: Option<Episode>, spoken: &Language) -> String {
    let what = ep.map_or(title.to_string(), |e| format!("{title} {e}"));
    match spoken.code {
        "en" => format!("No English subtitles exist for {what}"),
        _ => format!("No {} or English subtitles exist for {what}", spoken.name),
    }
}

fn sentence(e: &anyhow::Error) -> String {
    let s = format!("{e:#}");
    let mut c = s.chars();
    c.next().map_or(String::new(), |f| f.to_uppercase().chain(c).collect())
}

fn announce(s: &Shared) {
    let session = s.session();
    let update = match (session.is_paused(), session.current_group()) {
        (true, Some(_)) => Update::Paused,
        (_, Some(g)) => Update::Synced {
            label: session.label(g).to_string(),
            position: session.position().unwrap_or(0.0),
            speed: session.rate().unwrap_or(1.0),
        },
        _ if s.no_audio.load(Ordering::Relaxed) => Update::NoAudio,
        _ => Update::Listening {
            episodes: session.group_count(),
        },
    };
    drop(session);
    s.tell(update);
}

fn caption(s: &Shared, text: String) {
    *s.caption.lock().unwrap() = (!text.is_empty()).then(|| (Instant::now(), text));
}

fn listen(s: &Shared, recognizer: &Recognizer, all: &[Episode], want: &mpsc::Sender<Vec<Episode>>) {
    let mut steady = Captions::default();
    let mut last_pass = Instant::now();
    while !s.stopping() {
        let window = s.session().next_window();
        let Some(w) = window else {
            // Nothing more is coming that could change the last few words.
            if !steady.is_idle() && last_pass.elapsed() > Duration::from_millis(2500) && !steady.finish().is_empty() {
                caption(s, steady.page());
            }
            thread::sleep(Duration::from_millis(60));
            continue;
        };
        last_pass = Instant::now();
        let words = recognizer.words(&w.samples);
        let took = last_pass.elapsed();
        let mut session = s.session();
        let events = session.heard(&w, &words);
        let group = session.current_group();
        let ep = group.and_then(|g| session.episode(g));
        let mode = s.captions();
        // Check more often if this machine keeps up easily: words settle sooner.
        let quick = mode == CaptionMode::Steady && took < Duration::from_millis(400);
        session.search_every = quick.then_some(0.8);
        drop(session);
        match mode {
            _ if group.is_some() => steady = Captions::default(),
            CaptionMode::Off => {}
            CaptionMode::Steady => {
                let timed: Vec<(f64, String)> = words.iter().map(|(t, x)| (w.start + t, x.clone())).collect();
                if !steady.hear(&timed, w.end()).is_empty() {
                    caption(s, steady.page());
                }
            }
            CaptionMode::Fast => {
                // The last few seconds, about two lines' worth.
                let from = words.len().saturating_sub(14);
                caption(
                    s,
                    words[from..].iter().map(|x| x.1.as_str()).collect::<Vec<_>>().join(" "),
                );
            }
        }
        if events.iter().any(|e| matches!(e, Event::Locked { .. })) {
            if let Some(e) = ep {
                let _ = want.send(all.iter().filter(|x| **x > e).take(2).copied().collect());
            }
        }
        if !events.is_empty() {
            announce(s);
        }
    }
}

/// Pump audio into the session in real time and publish subtitle changes.
fn play(s: &Shared, source: Source) -> Result<()> {
    let (tx, mut rx) = mpsc::channel::<Vec<f32>>();
    let mut capture = None;
    let mut recording = None;
    match source {
        Source::System => capture = Some(Capture::start(tx.clone())?),
        Source::Recording { samples } => recording = Some((samples, 0usize)),
        Source::Feed { audio, microphone } => {
            rx = audio;
            s.session().ambient = microphone;
        }
    }
    let rate = capture.as_ref().map_or(SAMPLE_RATE as u32, |c| c.sample_rate);
    let mut resampler = resampler(rate)?;
    announce(s);

    let begin = Instant::now();
    let mut last_sound = Instant::now();
    let mut last_data = Instant::now();
    let mut last_check = Instant::now();
    let mut heard_any = false;
    let mut warned = false;
    let mut shown = Update::Subtitle {
        text: None,
        live: false,
    };
    while !s.stopping() {
        let mut chunk = match &mut recording {
            Some((all, at)) => {
                thread::sleep(Duration::from_millis(30));
                let upto = ((begin.elapsed().as_secs_f64() * SAMPLE_RATE as f64) as usize).min(all.len());
                let c = all[*at..upto].to_vec();
                *at = upto;
                if upto == all.len() {
                    return Ok(());
                }
                c
            }
            None => rx.recv_timeout(Duration::from_millis(40)).unwrap_or_default(),
        };
        while let Ok(more) = rx.try_recv() {
            chunk.extend(more);
        }
        if chunk.is_empty() {
            // Some devices stop calling back when nothing plays. Stand in for
            // the missing audio so a pause is still seen as one.
            if last_data.elapsed() > Duration::from_millis(1000) {
                let n = (last_data.elapsed().as_secs_f64() * SAMPLE_RATE as f64) as usize;
                last_data = Instant::now();
                feed(s, &vec![0.0; n]);
            }
        } else {
            last_data = Instant::now();
            if chunk.iter().any(|x| x.abs() > 1e-4) {
                last_sound = Instant::now();
                heard_any = true;
                if std::mem::take(&mut warned) {
                    s.no_audio.store(false, Ordering::Relaxed);
                    announce(s);
                }
            }
            let out = match &resampler {
                Some(r) => r.resample(&chunk, false),
                None => chunk,
            };
            feed(s, &out);
        }
        if !warned && !heard_any && last_sound.elapsed() > Duration::from_secs(8) {
            warned = true;
            s.no_audio.store(true, Ordering::Relaxed);
            s.tell(Update::NoAudio);
        }
        if last_check.elapsed() > Duration::from_secs(2) {
            last_check = Instant::now();
            if capture.as_ref().is_some_and(Capture::is_stale) {
                drop(capture.take());
                let c = Capture::start(tx.clone()).context("the audio output changed")?;
                resampler = self::resampler(c.sample_rate)?;
                capture = Some(c);
            }
        }

        // Aim slightly ahead: the window takes a frame or two to redraw.
        let now = {
            let mut session = s.session();
            let paused = session.is_paused();
            match session.current_group() {
                Some(_) => Update::Subtitle {
                    text: session.subtitle(0.05),
                    live: false,
                },
                None => {
                    let c = s.caption.lock().unwrap();
                    let text = c
                        .as_ref()
                        .filter(|c| !paused && c.0.elapsed() < Duration::from_secs(4))
                        .map(|c| c.1.clone());
                    Update::Subtitle {
                        live: text.is_some(),
                        text,
                    }
                }
            }
        };
        if now != shown {
            s.tell(now.clone());
            shown = now;
        }
    }
    Ok(())
}

fn feed(s: &Shared, samples: &[f32]) {
    let events = s.session().push_audio(samples);
    if !events.is_empty() {
        announce(s);
    }
}

fn resampler(rate: u32) -> Result<Option<LinearResampler>> {
    if rate as usize == SAMPLE_RATE {
        return Ok(None);
    }
    LinearResampler::create(rate as i32, SAMPLE_RATE as i32)
        .map(Some)
        .context("cannot convert the audio format")
}
