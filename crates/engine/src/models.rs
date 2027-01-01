//! Speech model downloads: pinned versions, checksummed, resumable.

use crate::net;
use anyhow::{bail, Context, Result};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeSet, VecDeque},
    fs,
    io::{Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        Mutex, OnceLock,
    },
    thread,
    time::Duration,
};

pub struct Model {
    pub name: &'static str,
    repo: &'static str,
    revision: &'static str,
    files: &'static [(&'static str, u64, &'static str)],
}

/// English only. The compact multilingual one below often returns nothing for
/// clear speech (k2-fsa/sherpa-onnx#4509); this one rarely does.
pub const PARAKEET_ENGLISH: Model = Model {
    name: "parakeet-v2",
    repo: "csukuangfj/sherpa-onnx-nemo-parakeet-tdt-0.6b-v2-int8",
    revision: "c71fb9dd741f3f98f5149db796c59affd29341f3",
    files: &[
        (
            "encoder.int8.onnx",
            652282309,
            "928beda4b0aeebed5f577a60d7047a798228073fc3d32782ed3e7526f5760353",
        ),
        (
            "decoder.int8.onnx",
            7257753,
            "4d097bae3bac5c96018d5293ba39f1b657296102b142affda40378f38b020f41",
        ),
        (
            "joiner.int8.onnx",
            1739080,
            "77a29f3e5ac7d37074e0af465391b80f314015d5b97f0f90c6c7767f1d56f428",
        ),
        (
            "tokens.txt",
            9384,
            "ec182b70dd42113aff6c5372c75cac58c952443eb22322f57bbd7f53977d497d",
        ),
    ],
};

pub const PARAKEET: Model = Model {
    name: "parakeet-v3",
    repo: "csukuangfj/sherpa-onnx-nemo-parakeet-tdt-0.6b-v3-int8",
    revision: "1b9656b62082e659d631466eedad15e7fa75b2e0",
    files: &[
        (
            "tokens.txt",
            93_939,
            "d58544679ea4bc6ac563d1f545eb7d474bd6cfa467f0a6e2c1dc1c7d37e3c35d",
        ),
        (
            "joiner.int8.onnx",
            6_355_277,
            "cbd02f3696e9944970111fb439d9c3fd365a80374565f13f2b9c7007d253fc98",
        ),
        (
            "decoder.int8.onnx",
            11_845_274,
            "0222a86147299d4dee90edf95b6d13827edb42ad8b7c9cf0b2582f030937c0b5",
        ),
        (
            "encoder.int8.onnx",
            653_312_901,
            "75746d7d8c3c386eb12e4a853f97bc821c577f2635aba078777ed3466c5dfd2f",
        ),
    ],
};

pub const WHISPER: Model = Model {
    name: "whisper-small",
    repo: "csukuangfj/sherpa-onnx-whisper-small",
    revision: "8f3c18b358db4d1f2fc1eae49d75cd20989e4309",
    files: &[
        (
            "small-tokens.txt",
            816_730,
            "b34b360dbb493e781e479794586d661700670d65564001f23024971d1f2fa126",
        ),
        (
            "small-encoder.int8.onnx",
            112_442_483,
            "4cbe7b22fa9026b843b60a68640c747de05bafb1a11b57edc0e66c232d9f33a9",
        ),
        (
            "small-decoder.int8.onnx",
            262_226_114,
            "acad50b5c782696e91b55914cc5ab4f756f1532f76e22aa6fc615f39fb69a8ee",
        ),
    ],
};

/// Tells voices apart, for speaker colours. By WeSpeaker, CC BY 4.0.
pub const VOICES: Model = Model {
    name: "voices",
    repo: "csukuangfj/speaker-embedding-models",
    revision: "7829dca2f727a909e19d85983779c16db91a8f98",
    files: &[(
        "wespeaker_en_voxceleb_resnet34_LM.onnx",
        26_530_589,
        "ce2c5db3fb2c438f1d58de35577c951bc27ea0d41ef74968de4a480a1a59e39b",
    )],
};

static DATA_DIR: OnceLock<PathBuf> = OnceLock::new();

/// Choose where files go. Android apps are told their folder at run time.
pub fn set_data_dir(dir: PathBuf) {
    let _ = DATA_DIR.set(dir);
}

pub fn data_dir() -> PathBuf {
    if let Some(d) = DATA_DIR.get() {
        return d.clone();
    }
    std::env::var_os("CUELOCK_HOME")
        .map(PathBuf::from)
        .or_else(|| dirs::data_local_dir().map(|d| d.join("cuelock")))
        .unwrap_or_else(|| PathBuf::from(".cuelock"))
}

impl Model {
    pub fn bytes(&self) -> u64 {
        self.files.iter().map(|f| f.1).sum()
    }

    fn dir(&self) -> PathBuf {
        data_dir().join("models").join(self.name)
    }

    pub fn is_installed(&self) -> bool {
        self.files
            .iter()
            .all(|f| fs::metadata(self.dir().join(f.0)).is_ok_and(|m| m.len() == f.1))
    }

    /// Download whatever is missing. `progress` gets (bytes done, bytes total)
    /// and returns false to cancel.
    pub fn install(&self, progress: &mut dyn FnMut(u64, u64) -> bool) -> Result<PathBuf> {
        let dir = self.dir();
        fs::create_dir_all(&dir).with_context(|| format!("cannot create {}", dir.display()))?;
        let mut done = 0;
        for (name, size, sha) in self.files {
            let path = dir.join(name);
            if !fs::metadata(&path).is_ok_and(|m| m.len() == *size) {
                let url = format!("https://huggingface.co/{}/resolve/{}/{name}", self.repo, self.revision);
                let mut tries = 0;
                while let Err(e) = fetch(&url, &path, *size, sha, &mut |n| progress(done + n, self.bytes())) {
                    tries += 1;
                    if tries >= 4 || e.to_string() == CANCELLED {
                        return Err(e.context("download failed"));
                    }
                    thread::sleep(Duration::from_secs(2 * tries));
                }
            }
            done += size;
        }
        Ok(dir)
    }
}

const CANCELLED: &str = "cancelled";
/// Files arrive in pieces of this size, several at a time. One connection is
/// often held far below what the line can carry.
const PIECE: u64 = 4 << 20;
const CONNECTIONS: usize = 6;

/// Download into `<name>.part`, noting finished pieces in `<name>.pieces`, so
/// that an interrupted download carries on where it was.
fn fetch(url: &str, path: &Path, size: u64, sha: &str, progress: &mut dyn FnMut(u64) -> bool) -> Result<()> {
    let part = path.with_extension("part");
    let notes = path.with_extension("pieces");
    let count = size.div_ceil(PIECE);
    let length = |i: u64| PIECE.min(size - i * PIECE);

    let finished: BTreeSet<u64> = match fs::read_to_string(&notes) {
        Ok(t) if part.exists() => t
            .lines()
            .filter_map(|l| l.parse().ok())
            .filter(|i| *i < count)
            .collect(),
        // Before 0.4.1 files were fetched front to back, without notes.
        _ => (0..fs::metadata(&part).map_or(0, |m| m.len().min(size)) / PIECE).collect(),
    };
    fs::write(&notes, finished.iter().map(|i| format!("{i}\n")).collect::<String>())?;
    fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(false)
        .open(&part)?
        .set_len(size)?;

    let todo = Mutex::new((0..count).filter(|i| !finished.contains(i)).collect::<VecDeque<_>>());
    let have = AtomicU64::new(finished.iter().map(|i| length(*i)).sum());
    let stop = AtomicBool::new(false);
    let failure = Mutex::new(None);
    let noted = Mutex::new(fs::OpenOptions::new().append(true).open(&notes)?);
    let worker = || {
        while !stop.load(Ordering::Relaxed) {
            let Some(i) = todo.lock().unwrap().pop_front() else {
                return;
            };
            let result = piece(url, &part, i * PIECE, length(i), &have, &stop)
                .and_then(|()| Ok(writeln!(noted.lock().unwrap(), "{i}")?));
            if let Err(e) = result {
                stop.store(true, Ordering::Relaxed);
                failure.lock().unwrap().get_or_insert(e);
            }
        }
    };
    let cancelled = thread::scope(|scope| {
        let workers: Vec<_> = (0..CONNECTIONS).map(|_| scope.spawn(worker)).collect();
        let mut cancelled = false;
        while workers.iter().any(|w| !w.is_finished()) {
            if !cancelled && !progress(have.load(Ordering::Relaxed)) {
                cancelled = true;
                stop.store(true, Ordering::Relaxed);
            }
            thread::sleep(Duration::from_millis(50));
        }
        cancelled
    });
    if cancelled {
        bail!(CANCELLED);
    }
    if let Some(e) = failure.into_inner().unwrap() {
        return Err(e);
    }

    let mut hash = Sha256::new();
    std::io::copy(&mut fs::File::open(&part)?, &mut hash)?;
    let got = hash.finalize().iter().map(|b| format!("{b:02x}")).collect::<String>();
    let _ = fs::remove_file(&notes);
    if got != sha {
        fs::remove_file(&part)?;
        bail!("checksum mismatch");
    }
    fs::rename(&part, path)?;
    Ok(())
}

fn piece(url: &str, part: &Path, from: u64, length: u64, have: &AtomicU64, stop: &AtomicBool) -> Result<()> {
    let mut tries = 0;
    loop {
        let mut got = 0;
        let e = match attempt(url, part, from, length, &mut got, have, stop) {
            Ok(()) => return Ok(()),
            Err(e) => e,
        };
        have.fetch_sub(got, Ordering::Relaxed);
        tries += 1;
        if tries >= 4 || stop.load(Ordering::Relaxed) {
            return Err(e);
        }
        thread::sleep(Duration::from_secs(tries));
    }
}

fn attempt(
    url: &str,
    part: &Path,
    from: u64,
    length: u64,
    got: &mut u64,
    have: &AtomicU64,
    stop: &AtomicBool,
) -> Result<()> {
    let res = net::agent()
        .get(url)
        .header("Range", format!("bytes={from}-{}", from + length - 1))
        .config()
        // A connection that went quiet must not hold everything up for ever.
        .timeout_recv_body(Some(Duration::from_secs(300)))
        .build()
        .call()?;
    if res.status() != 206 {
        bail!("the server cannot send parts of a file");
    }
    let mut out = fs::OpenOptions::new().write(true).open(part)?;
    out.seek(SeekFrom::Start(from))?;
    let mut body = res.into_body().into_reader().take(length);
    let mut buf = vec![0; 1 << 16];
    while *got < length {
        if stop.load(Ordering::Relaxed) {
            bail!(CANCELLED);
        }
        let n = body.read(&mut buf)?;
        if n == 0 {
            bail!("connection dropped");
        }
        out.write_all(&buf[..n])?;
        *got += n as u64;
        have.fetch_add(n as u64, Ordering::Relaxed);
    }
    Ok(())
}

/// Delete speech models that are no longer used, now that `current` works.
pub fn tidy(current: &Model) {
    let used = |m: &Model| m.dir().join("used");
    let _ = fs::write(used(current), "");
    for m in [&PARAKEET_ENGLISH, &PARAKEET, &WHISPER] {
        if m.name == current.name || !m.dir().exists() {
            continue;
        }
        let age = fs::metadata(used(m))
            .and_then(|f| f.modified())
            .map(|t| t.elapsed().unwrap_or_default());
        let stale = match age {
            Ok(age) => age > Duration::from_secs(60 * 86_400),
            // English used the multilingual model before 0.4.0, and no longer does.
            Err(_) if m.name == PARAKEET.name => true,
            Err(_) => {
                let _ = fs::write(used(m), "");
                false
            }
        };
        if stale {
            let _ = fs::remove_dir_all(m.dir());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{io::BufRead, net::TcpListener, sync::atomic::AtomicUsize, sync::Arc};

    /// Serves ranges of `data`, hanging up early on every fifth request.
    fn serve(data: Arc<Vec<u8>>, served: Arc<AtomicUsize>) -> String {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/file", l.local_addr().unwrap());
        thread::spawn(move || {
            for (n, c) in l.incoming().enumerate() {
                let (data, served) = (data.clone(), served.clone());
                thread::spawn(move || {
                    let mut c = c.unwrap();
                    let mut range = (0, 0);
                    for line in std::io::BufReader::new(c.try_clone().unwrap()).lines() {
                        let line = line.unwrap().to_lowercase();
                        if let Some(r) = line.strip_prefix("range: bytes=") {
                            let (a, b) = r.split_once('-').unwrap();
                            range = (a.parse().unwrap(), b.parse::<usize>().unwrap() + 1);
                        }
                        if line.is_empty() {
                            break;
                        }
                    }
                    let part = &data[range.0..range.1];
                    let head = "HTTP/1.1 206 Partial Content\r\nConnection: close\r\nContent-Length:";
                    write!(c, "{head} {}\r\n\r\n", part.len()).unwrap();
                    let cut = if n % 5 == 4 { part.len() / 2 } else { part.len() };
                    served.fetch_add(cut, Ordering::Relaxed);
                    let _ = c.write_all(&part[..cut]);
                });
            }
        });
        url
    }

    #[test]
    fn downloads_in_pieces_and_carries_on() {
        let size = 9 * PIECE as usize + 12_345;
        let data: Arc<Vec<u8>> = Arc::new((0..size).map(|i| (i * 7 + i / 999) as u8).collect());
        let sha = Sha256::digest(&*data)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>();
        let served = Arc::new(AtomicUsize::new(0));
        let url = serve(data.clone(), served.clone());
        let dir = std::env::temp_dir().join(format!("cuelock-fetch-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("model.onnx");

        // Left behind by an older version: the first two pieces and a bit.
        fs::write(path.with_extension("part"), &data[..2 * PIECE as usize + 99]).unwrap();
        // Cancelled part way.
        let e = fetch(&url, &path, size as u64, &sha, &mut |n| n < 5 * PIECE).unwrap_err();
        assert_eq!(e.to_string(), CANCELLED);
        assert!(!path.exists());
        fetch(&url, &path, size as u64, &sha, &mut |_| true).unwrap();
        assert!(fs::read(&path).unwrap() == *data);
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1, "leftovers");

        let wrong = fetch(&url, &path, size as u64, "0", &mut |_| true).unwrap_err();
        assert_eq!(wrong.to_string(), "checksum mismatch");
        fs::remove_dir_all(&dir).unwrap();
    }
}
