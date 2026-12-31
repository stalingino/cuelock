//! What `Native.kt` calls. Everything but audio crosses over as JSON.

use anyhow::{Context, Result};
use cuelock_core::Query;
use cuelock_engine::{
    language::{self, LANGUAGES},
    live::{CaptionMode, Live, Request, Source},
    models,
    subtitles::{self, Title},
};
use jni::{
    objects::{JClass, JObject, JShortArray, JString, JValue},
    sys::{jboolean, jdouble, jint, jlong, jstring},
    JNIEnv,
};
use serde::Deserialize;
use serde_json::json;
use std::{
    path::PathBuf,
    sync::mpsc::{channel, Sender},
};

struct Handle {
    live: Live,
    audio: Sender<Vec<f32>>,
}

#[derive(Deserialize)]
struct Start {
    title: Option<Title>,
    season: Option<u32>,
    episode: Option<u32>,
    files: Vec<PathBuf>,
    spoken: String,
    show: String,
    captions: CaptionMode,
    colours: bool,
    microphone: bool,
}

fn text(env: &mut JNIEnv, s: &JString) -> Result<String> {
    Ok(env.get_string(s)?.into())
}

fn reply(env: &mut JNIEnv, s: String) -> jstring {
    env.new_string(s).map_or(std::ptr::null_mut(), |s| s.into_raw())
}

#[no_mangle]
pub extern "system" fn Java_io_github_stalingino_cuelock_Native_init(mut env: JNIEnv, _: JClass, dir: JString) {
    if let Ok(d) = text(&mut env, &dir) {
        models::set_data_dir(d.into());
    }
}

#[no_mangle]
pub extern "system" fn Java_io_github_stalingino_cuelock_Native_languages(mut env: JNIEnv, _: JClass) -> jstring {
    let all: Vec<_> = LANGUAGES
        .iter()
        .map(|l| json!({ "code": l.code, "name": l.name, "ready": cuelock_engine::asr::model_for(l, &cuelock_engine::asr::Task::Transcribe).is_installed() }))
        .collect();
    reply(&mut env, json!(all).to_string())
}

#[no_mangle]
pub extern "system" fn Java_io_github_stalingino_cuelock_Native_find(
    mut env: JNIEnv,
    _: JClass,
    query: JString,
) -> jstring {
    let found = text(&mut env, &query).and_then(|q| {
        let q = Query::parse(&q);
        let titles = subtitles::search(&q)?;
        Ok(json!({ "titles": titles, "season": q.season, "episode": q.episode }))
    });
    let out = found.unwrap_or_else(|e| json!({ "error": format!("{e:#}") }));
    reply(&mut env, out.to_string())
}

/// Returns 0 if the request made no sense.
#[no_mangle]
pub extern "system" fn Java_io_github_stalingino_cuelock_Native_start(
    mut env: JNIEnv,
    _: JClass,
    request: JString,
    listener: JObject,
) -> jlong {
    let begin = |env: &mut JNIEnv| -> Result<Handle> {
        let r: Start = serde_json::from_str(&text(env, &request)?)?;
        let request = Request {
            title: r.title,
            season: r.season,
            episode: r.episode,
            files: r.files,
            spoken: language::find(&r.spoken).context("unknown language")?,
            show: language::find(&r.show).context("unknown language")?,
            captions: r.captions,
            colours: r.colours,
        };
        let vm = env.get_java_vm()?;
        let listener = env.new_global_ref(&listener)?;
        let (audio, rx) = channel();
        let source = Source::Feed {
            audio: rx,
            microphone: r.microphone,
        };
        let live = Live::start(request, source, move |update| {
            let Ok(mut env) = vm.attach_current_thread() else {
                return;
            };
            let Ok(json) = serde_json::to_string(&update) else {
                return;
            };
            // A frame per call: this runs for hours on threads Java never
            // returns to, so local references would pile up.
            let _ = env.with_local_frame(4, |env| -> jni::errors::Result<()> {
                let s = env.new_string(json)?;
                env.call_method(&listener, "onUpdate", "(Ljava/lang/String;)V", &[JValue::Object(&s)])?;
                Ok(())
            });
            if env.exception_check().unwrap_or(false) {
                let _ = env.exception_describe();
                let _ = env.exception_clear();
            }
        });
        Ok(Handle { live, audio })
    };
    begin(&mut env).map_or(0, |h| Box::into_raw(Box::new(h)) as jlong)
}

/// # Safety
/// `handle` must come from `start` and not have been passed to `stop`.
unsafe fn borrow<'a>(handle: jlong) -> Option<&'a Handle> {
    (handle as *const Handle).as_ref()
}

/// Add 16 kHz mono audio.
#[no_mangle]
pub extern "system" fn Java_io_github_stalingino_cuelock_Native_push(
    env: JNIEnv,
    _: JClass,
    handle: jlong,
    samples: JShortArray,
    count: jint,
) {
    let mut buf = vec![0i16; count.max(0) as usize];
    if env.get_short_array_region(&samples, 0, &mut buf).is_err() {
        return;
    }
    // SAFETY: `CaptionService` stops its audio thread before calling `stop`.
    if let Some(h) = unsafe { borrow(handle) } {
        let _ = h.audio.send(buf.iter().map(|s| *s as f32 / 32768.0).collect());
    }
}

#[no_mangle]
pub extern "system" fn Java_io_github_stalingino_cuelock_Native_nudge(
    _: JNIEnv,
    _: JClass,
    handle: jlong,
    seconds: jdouble,
) -> jdouble {
    // SAFETY: called on the main thread, as is `stop`.
    unsafe { borrow(handle) }.map_or(0.0, |h| h.live.nudge(seconds))
}

/// `mode` is "steady", "fast" or "off".
#[no_mangle]
pub extern "system" fn Java_io_github_stalingino_cuelock_Native_captions(
    mut env: JNIEnv,
    _: JClass,
    handle: jlong,
    mode: JString,
) {
    let mode = text(&mut env, &mode)
        .ok()
        .and_then(|m| serde_json::from_value(json!(m)).ok());
    // SAFETY: called on the main thread, as is `stop`.
    if let (Some(h), Some(mode)) = (unsafe { borrow(handle) }, mode) {
        h.live.set_captions(mode);
    }
}

#[no_mangle]
pub extern "system" fn Java_io_github_stalingino_cuelock_Native_colours(
    _: JNIEnv,
    _: JClass,
    handle: jlong,
    on: jboolean,
) {
    // SAFETY: called on the main thread, as is `stop`.
    if let Some(h) = unsafe { borrow(handle) } {
        h.live.set_colours(on != 0);
    }
}

#[no_mangle]
pub extern "system" fn Java_io_github_stalingino_cuelock_Native_stop(_: JNIEnv, _: JClass, handle: jlong) {
    if handle != 0 {
        // SAFETY: made by `Box::into_raw` in `start`; Kotlin forgets it after this.
        let h = unsafe { Box::from_raw(handle as *mut Handle) };
        // Ending can wait on a download or a recognition pass.
        std::thread::spawn(move || drop(h));
    }
}
