//! Speech model downloads: pinned versions, checksummed, resumable.

use crate::net;
use anyhow::{bail, Context, Result};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::OnceLock,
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
                    std::thread::sleep(std::time::Duration::from_secs(2 * tries));
                }
            }
            done += size;
        }
        Ok(dir)
    }
}

const CANCELLED: &str = "cancelled";

fn fetch(url: &str, path: &Path, size: u64, sha: &str, progress: &mut dyn FnMut(u64) -> bool) -> Result<()> {
    let part = path.with_extension("part");
    let mut hash = Sha256::new();
    let mut have = 0u64;
    if let Ok(mut f) = fs::File::open(&part) {
        have = std::io::copy(&mut f, &mut hash)?;
    }
    if have > size {
        fs::remove_file(&part)?;
        bail!("partial download was damaged");
    }
    if have < size {
        let mut req = net::agent().get(url);
        if have > 0 {
            req = req.header("Range", format!("bytes={have}-"));
        }
        let res = req.call()?;
        if have > 0 && res.status() != 206 {
            have = 0;
            hash = Sha256::new();
        }
        let mut out = fs::OpenOptions::new()
            .create(true)
            .write(true)
            .append(have > 0)
            .truncate(have == 0)
            .open(&part)?;
        let mut body = res.into_body().into_reader();
        let mut buf = vec![0; 1 << 17];
        loop {
            let n = body.read(&mut buf)?;
            if n == 0 {
                break;
            }
            out.write_all(&buf[..n])?;
            hash.update(&buf[..n]);
            have += n as u64;
            if !progress(have) {
                bail!(CANCELLED);
            }
        }
        out.sync_all()?;
    }
    if have != size {
        bail!("connection dropped at {have} of {size} bytes");
    }
    let got = hash.finalize().iter().map(|b| format!("{b:02x}")).collect::<String>();
    if got != sha {
        fs::remove_file(&part)?;
        bail!("checksum mismatch");
    }
    fs::rename(&part, path)?;
    Ok(())
}
