//! Android only gives audio to Java code, which feeds it in through
//! [`crate::live::Source::Feed`].

use anyhow::{bail, Result};
use std::sync::mpsc::Sender;

pub struct Capture {
    pub sample_rate: u32,
}

impl Capture {
    pub fn start(_: Sender<Vec<f32>>) -> Result<Capture> {
        bail!("system audio has to be fed in on Android")
    }

    pub fn is_stale(&self) -> bool {
        false
    }
}
