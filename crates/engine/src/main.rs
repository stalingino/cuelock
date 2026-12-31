//! Command-line version: prints synced subtitles in the terminal.

use anyhow::{bail, Context, Result};
use cuelock_core::Query;
use cuelock_engine::{
    language,
    live::{CaptionMode, Live, Request, Source, Span, Update},
    subtitles,
};
use std::{io::IsTerminal, path::PathBuf};

const HELP: &str = "\
cuelock: subtitles that follow whatever your computer is playing

  cuelock \"Severance S2E3\"            find subtitles, listen, stay in sync
  cuelock Severance                    work out which episode is playing
  cuelock --file movie.srt             use your own subtitle file (repeatable)

  --spoken <lang>    language being spoken        (default en)
  --show <lang>      language of the subtitles    (default: same as spoken)
  --captions <mode>  until a subtitle matches: steady (default), fast or off
  --no-colours       do not colour text by speaker
  --wav <file>       listen to a 16 kHz mono recording instead of the system
  --languages        list languages";

/// In the speaker's colour, using terminal escape codes.
fn paint(s: &Span) -> String {
    let text = s.text.replace('\n', " / ");
    match s.colour.and_then(|c| u32::from_str_radix(&c[1..], 16).ok()) {
        Some(c) => format!("\x1b[38;2;{};{};{}m{text}\x1b[0m", c >> 16, c >> 8 & 255, c & 255),
        None => text,
    }
}

fn main() -> Result<()> {
    let mut args = std::env::args().skip(1);
    let (mut title, mut files, mut wav) = (Vec::new(), Vec::<PathBuf>::new(), None);
    let (mut spoken, mut show, mut captions) = ("en".to_string(), None, CaptionMode::Steady);
    // Colour codes would only be noise in a file.
    let mut colours = std::io::stdout().is_terminal();
    while let Some(a) = args.next() {
        let mut value = || args.next().with_context(|| format!("{a} needs a value"));
        match a.as_str() {
            "-h" | "--help" => {
                println!("{HELP}");
                return Ok(());
            }
            "-V" | "--version" => {
                println!("cuelock {}", env!("CARGO_PKG_VERSION"));
                return Ok(());
            }
            "--languages" => {
                language::LANGUAGES
                    .iter()
                    .for_each(|l| println!("{}  {}", l.code, l.name));
                return Ok(());
            }
            "--file" => files.push(value()?.into()),
            "--spoken" => spoken = value()?,
            "--show" => show = Some(value()?),
            "--wav" => wav = Some(value()?),
            "--captions" => {
                captions = match value()?.as_str() {
                    "steady" => CaptionMode::Steady,
                    "fast" => CaptionMode::Fast,
                    "off" => CaptionMode::Off,
                    x => bail!("--captions is steady, fast or off, not {x}"),
                }
            }
            "--no-colours" | "--no-colors" => colours = false,
            "--colours" | "--colors" => colours = true,
            "--no-captions" => captions = CaptionMode::Off,
            x if x.starts_with('-') => bail!("unknown option {x}\n\n{HELP}"),
            _ => title.push(a),
        }
    }
    if title.is_empty() && files.is_empty() {
        println!("{HELP}");
        return Ok(());
    }
    let lang = |c: &str| language::find(c).with_context(|| format!("unknown language {c}; see --languages"));
    let q = Query::parse(&title.join(" "));
    let picked = match title.is_empty() {
        true => None,
        false => {
            let t = subtitles::search(&q)?
                .into_iter()
                .next()
                .with_context(|| format!("nothing found for \"{}\"", q.title))?;
            eprintln!("Title: {} ({})", t.name, t.year);
            Some(t)
        }
    };
    let source = match wav {
        None => Source::System,
        Some(p) => {
            let w = sherpa_onnx::Wave::read(&p).with_context(|| format!("cannot read {p}"))?;
            if w.sample_rate() != 16_000 {
                bail!("{p} must be a 16 kHz mono wav");
            }
            Source::Recording {
                samples: w.samples().to_vec(),
            }
        }
    };
    let req = Request {
        title: picked,
        season: q.season,
        episode: q.episode,
        files,
        spoken: lang(&spoken)?,
        show: lang(show.as_deref().unwrap_or(&spoken))?,
        captions,
        colours,
    };
    Live::start(req, source, |u| match u {
        Update::Subtitle { spans, .. } if spans.is_empty() => {}
        Update::Subtitle { spans, live } => {
            let text: String = spans.iter().map(paint).collect();
            println!("{}{text}", if live { "~ " } else { "" })
        }
        Update::Downloading { done, total } => eprint!("\rDownloading speech model {}%   ", done * 100 / total.max(1)),
        Update::Preparing { detail } => eprintln!("\r{detail}..."),
        Update::Listening { episodes } => eprintln!("[listening, {episodes} loaded]"),
        Update::Synced { label, position, speed } => eprintln!(
            "[synced: {label} at {}:{:02}{}]",
            position as u32 / 60,
            position as u32 % 60,
            if (speed - 1.0).abs() > 0.02 {
                format!(", {speed:.2}x")
            } else {
                String::new()
            }
        ),
        Update::Paused => eprintln!("[paused]"),
        Update::NoAudio => eprintln!("[no sound yet: is something playing, and is system audio recording allowed?]"),
        Update::Notice { text } if text.is_empty() => {}
        Update::Notice { text } => eprintln!("[{text}]"),
        Update::Stopped { error } => {
            if let Some(e) = error {
                eprintln!("Stopped: {e}")
            }
        }
    })
    .wait();
    Ok(())
}
