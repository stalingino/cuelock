pub mod asr;
#[cfg_attr(target_os = "android", path = "no_capture.rs")]
pub mod capture;
pub mod colours;
pub mod language;
pub mod live;
pub mod models;
pub mod net;
pub mod subtitles;
