//! Captures whatever the computer is playing, with no virtual audio driver:
//! a Core Audio process tap on macOS 14.6+, WASAPI loopback on Windows, and
//! the output's monitor source on Linux (PulseAudio or PipeWire).

use anyhow::{bail, Context, Result};
use cpal::{
    traits::{DeviceTrait, HostTrait, StreamTrait},
    ErrorKind, FromSample, Sample, SampleFormat, SizedSample,
};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    mpsc::Sender,
    Arc,
};

pub struct Capture {
    _stream: cpal::Stream,
    pub sample_rate: u32,
    pub device: String,
    failed: Arc<AtomicBool>,
}

#[cfg(not(target_os = "linux"))]
fn host() -> Result<cpal::Host> {
    Ok(cpal::default_host())
}

#[cfg(target_os = "linux")]
fn host() -> Result<cpal::Host> {
    cpal::host_from_id(cpal::HostId::PulseAudio).context("PulseAudio or PipeWire is needed to listen to system audio")
}

/// The device to record from and its format.
fn open_output() -> Result<(cpal::Device, cpal::SupportedStreamConfig)> {
    let host = host()?;
    let output = host.default_output_device().context("no audio output device found")?;
    if cfg!(target_os = "linux") {
        let wanted = format!("{}.monitor", output.id()?);
        let monitor = host
            .devices()?
            .find(|d| d.id().is_ok_and(|i| i.to_string() == wanted))
            .context("the audio output cannot be monitored")?;
        let config = monitor.default_input_config()?;
        return Ok((monitor, config));
    }
    let config = output
        .default_output_config()
        .context("cannot read the audio output format")?;
    Ok((output, config))
}

/// Identifies the current output, to notice when headphones are plugged in.
fn current_output() -> Option<String> {
    host().ok()?.default_output_device()?.id().ok().map(|i| i.to_string())
}

const DENIED: &str = if cfg!(target_os = "macos") {
    "cannot listen to system audio. Allow Cuelock under System Settings > Privacy & Security > Screen & System Audio Recording"
} else {
    "cannot listen to system audio"
};

impl Capture {
    /// Start sending mono chunks at `sample_rate`.
    pub fn start(tx: Sender<Vec<f32>>) -> Result<Capture> {
        let (device, config) = open_output()?;
        let failed = Arc::new(AtomicBool::new(false));
        let format = config.sample_format();
        let mut sc: cpal::StreamConfig = config.into();
        if cfg!(target_os = "linux") {
            // The default is seconds long, which would look like stop and go.
            sc.buffer_size = cpal::BufferSize::Fixed(sc.sample_rate / 40);
        }
        let stream = match format {
            SampleFormat::F32 => open::<f32>(&device, sc, tx, &failed),
            SampleFormat::I16 => open::<i16>(&device, sc, tx, &failed),
            SampleFormat::I32 => open::<i32>(&device, sc, tx, &failed),
            f => bail!("unsupported audio format {f}"),
        }
        .context(DENIED)?;
        stream.play()?;
        Ok(Capture {
            _stream: stream,
            sample_rate: sc.sample_rate,
            device: current_output().unwrap_or_default(),
            failed,
        })
    }

    /// The device vanished or its format changed: start a new capture.
    pub fn is_stale(&self) -> bool {
        self.failed.load(Ordering::Relaxed) || current_output().is_some_and(|d| d != self.device)
    }
}

fn open<T: SizedSample>(
    device: &cpal::Device,
    config: cpal::StreamConfig,
    tx: Sender<Vec<f32>>,
    failed: &Arc<AtomicBool>,
) -> Result<cpal::Stream>
where
    f32: FromSample<T>,
{
    let channels = config.channels.max(1) as usize;
    let failed = failed.clone();
    Ok(device.build_input_stream(
        config,
        move |data: &[T], _: &_| {
            let mono = data
                .chunks_exact(channels)
                .map(|f| f.iter().map(|s| f32::from_sample(*s)).sum::<f32>() / channels as f32)
                .collect();
            let _ = tx.send(mono);
        },
        move |e| {
            if !matches!(e.kind(), ErrorKind::Xrun | ErrorKind::RealtimeDenied) {
                failed.store(true, Ordering::Relaxed);
            }
        },
        None,
    )?)
}
