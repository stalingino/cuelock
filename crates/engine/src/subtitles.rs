//! Finds titles, episode lists and subtitle files. No account or key needed:
//! it uses the public Stremio add-ons for Cinemeta and OpenSubtitles.

use crate::{language::Language, models::data_dir, net};
use anyhow::{bail, Result};
use cuelock_core::{srt, Cue, Episode, Query};
use serde::{Deserialize, Serialize};
use std::{fs, path::Path, time::Duration};

const META: &str = "https://v3-cinemeta.strem.io";
const SUBS: &str = "https://opensubtitles-v3.strem.io";

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Title {
    pub id: String,
    pub name: String,
    pub year: String,
    pub series: bool,
}

pub fn search(q: &Query) -> Result<Vec<Title>> {
    if q.title.trim().is_empty() {
        return Ok(Vec::new());
    }
    let mut kinds = vec!["series", "movie"];
    if q.season.is_some() {
        kinds.pop();
    }
    let mut found = Vec::new();
    let mut error = None;
    for kind in &kinds {
        let url = format!("{META}/catalog/{kind}/top/search={}.json", net::encode(&q.title));
        match net::get_json(&url) {
            Ok(v) => found.extend(
                v["metas"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .enumerate()
                    .filter_map(|(rank, m)| {
                        Some((
                            rank,
                            Title {
                                id: m["id"].as_str().filter(|i| i.starts_with("tt"))?.into(),
                                name: m["name"].as_str()?.into(),
                                year: m["releaseInfo"].as_str().unwrap_or("").into(),
                                series: *kind == "series",
                            },
                        ))
                    }),
            ),
            Err(e) => error = Some(e),
        }
    }
    if let (true, Some(e)) = (found.is_empty(), error) {
        return Err(e);
    }
    let want = cuelock_core::text::words(&q.title);
    let year = q.year.map(|y| y.to_string());
    found.sort_by_key(|(rank, t)| {
        let exact = cuelock_core::text::words(&t.name) == want;
        let year_ok = year.as_ref().is_none_or(|y| t.year.starts_with(y.as_str()));
        (!year_ok, !exact, *rank)
    });
    Ok(found.into_iter().map(|f| f.1).take(12).collect())
}

/// Every numbered episode, in order. Specials are left out.
pub fn episodes(t: &Title) -> Result<Vec<Episode>> {
    let v = net::get_json(&format!("{META}/meta/series/{}.json", t.id))?;
    let mut out: Vec<Episode> = v["meta"]["videos"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|e| {
            Some(Episode {
                season: e["season"].as_u64()? as u32,
                number: e["episode"].as_u64().or(e["number"].as_u64())? as u32,
            })
        })
        .filter(|e| e.season > 0)
        .collect();
    out.sort();
    out.dedup();
    if out.is_empty() {
        bail!("no episode list found for {}", t.name);
    }
    Ok(out)
}

#[derive(Default)]
pub struct Files {
    /// In the spoken language, for matching. Several releases of the same thing.
    pub spoken: Vec<Vec<Cue>>,
    /// In English, when nothing exists in the spoken language.
    pub english: Vec<Vec<Cue>>,
    /// In the language to show, if different from the spoken one.
    pub show: Option<Vec<Cue>>,
}

/// Look up and download the files for one film or episode. `background` lookups
/// take one version each and leave gaps, to go easy on a free service.
pub fn fetch(t: &Title, ep: Option<Episode>, spoken: &Language, show: &Language, background: bool) -> Result<Files> {
    let versions = if background { 1 } else { 3 };
    let gap = Duration::from_millis(if background { 1500 } else { 150 });
    let path = match ep {
        Some(e) => format!("series/{}:{}:{}", t.id, e.season, e.number),
        None => format!("movie/{}", t.id),
    };
    let v = listing(&path, gap)?;
    let all: Vec<&serde_json::Value> = v["subtitles"].as_array().into_iter().flatten().collect();
    let load = |lang: &Language, limit: usize| -> Result<Vec<Vec<Cue>>> {
        let mut out = Vec::new();
        for s in all
            .iter()
            .filter(|s| s["lang"].as_str().is_some_and(|c| lang.subs.contains(&c)))
        {
            let (Some(id), Some(url)) = (s["id"].as_str(), s["url"].as_str()) else {
                continue;
            };
            match download(id, url, gap) {
                // Skip trailers, "forced" files and credits-only uploads.
                Ok(cues) if cues.len() >= 40 => out.push(cues),
                // Being told to wait is no reason to think there are no files.
                Err(e) if out.is_empty() && e.is::<net::Busy>() => return Err(e),
                _ => {}
            }
            if out.len() == limit {
                break;
            }
        }
        Ok(out)
    };
    let mut files = Files {
        spoken: load(spoken, versions)?,
        ..Default::default()
    };
    if files.spoken.is_empty() && spoken.code != "en" {
        files.english = load(crate::language::find("en").unwrap(), versions)?;
    }
    let matched_in = if files.spoken.is_empty() { "en" } else { spoken.code };
    if show.code != matched_in {
        files.show = load(show, 1)?.pop();
    }
    Ok(files)
}

/// Which files exist, remembered for a day.
fn listing(path: &str, gap: Duration) -> Result<serde_json::Value> {
    let cached = data_dir()
        .join("listings")
        .join(format!("{}.json", path.replace(['/', ':'], "_")));
    let fresh = fs::metadata(&cached)
        .and_then(|m| m.modified())
        .is_ok_and(|t| t.elapsed().is_ok_and(|age| age < Duration::from_secs(24 * 3600)));
    if fresh {
        if let Some(v) = fs::read(&cached).ok().and_then(|b| serde_json::from_slice(&b).ok()) {
            return Ok(v);
        }
    }
    std::thread::sleep(gap);
    let v = net::get_json(&format!("{SUBS}/subtitles/{path}.json"))?;
    // An empty answer may just be too early; ask again next time.
    if v["subtitles"].as_array().is_some_and(|a| !a.is_empty()) {
        if let Some(dir) = cached.parent() {
            let _ = fs::create_dir_all(dir);
            let _ = fs::write(&cached, v.to_string());
        }
    }
    Ok(v)
}

fn download(id: &str, url: &str, gap: Duration) -> Result<Vec<Cue>> {
    let dir = data_dir().join("subtitles");
    let safe: String = id.chars().filter(|c| c.is_ascii_alphanumeric()).collect();
    let cached = dir.join(format!("{safe}.srt"));
    if let Ok(s) = fs::read_to_string(&cached) {
        return Ok(srt::parse(&s));
    }
    if !url.starts_with("https://") {
        bail!("refusing a non-https subtitle link");
    }
    std::thread::sleep(gap);
    let s = net::get_text(url)?;
    let cues = srt::parse(&s);
    if !cues.is_empty() {
        fs::create_dir_all(&dir)?;
        fs::write(&cached, &s)?;
    }
    Ok(cues)
}

/// A subtitle file from disk, with the episode if its name says so.
pub fn read_file(path: &Path) -> Result<(String, Option<Episode>, Vec<Cue>)> {
    let bytes = fs::read(path)?;
    // Older files are often Windows-1252 rather than UTF-8.
    let s = String::from_utf8(bytes).unwrap_or_else(|e| e.as_bytes().iter().map(|b| *b as char).collect());
    let cues = srt::parse(&s);
    if cues.is_empty() {
        bail!("{} has no subtitles in it", path.display());
    }
    let name = path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let q = Query::parse(&format!("x {}", name.replace(['.', '_', '-', '[', ']'], " ")));
    let ep = q
        .season
        .zip(q.episode)
        .map(|(season, number)| Episode { season, number });
    Ok((name, ep, cues))
}
