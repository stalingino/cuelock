//! Works out where playback is by matching heard words against subtitle files.
//!
//! This crate does no audio capture, speech recognition or networking, so all
//! of the timing logic can be tested deterministically.

pub mod align;
pub mod captions;
pub mod index;
pub mod session;
pub mod srt;
pub mod text;
pub mod title;
pub mod tracker;
pub mod voices;

pub use index::{DocId, Heard, Index, Match};
pub use session::{Event, Line, Session, Window, SAMPLE_RATE};
pub use srt::Cue;
pub use title::{Episode, Query};
