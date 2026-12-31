#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use cuelock_core::Query;
use cuelock_engine::{
    language::{self, LANGUAGES},
    live::{CaptionMode, Live, Request, Source, Update},
    subtitles::{self, Title},
};
use serde::{Deserialize, Serialize};
use std::{
    path::PathBuf,
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Mutex,
    },
};
use tauri::{
    menu::{Menu, MenuItem},
    tray::TrayIconBuilder,
    AppHandle, Emitter, LogicalSize, Manager, PhysicalPosition, State, WebviewWindow, WindowEvent,
};
use tauri_plugin_dialog::DialogExt;
use tauri_plugin_global_shortcut::{Code, GlobalShortcutExt, Modifiers, Shortcut, ShortcutState};

#[derive(Default)]
struct App {
    live: Mutex<Option<Live>>,
    /// Counts starts, so a session that is still shutting down stays quiet.
    run: Arc<AtomicU64>,
}

#[derive(Serialize)]
struct Lang {
    code: &'static str,
    name: &'static str,
}

#[tauri::command]
fn languages() -> Vec<Lang> {
    LANGUAGES
        .iter()
        .map(|l| Lang {
            code: l.code,
            name: l.name,
        })
        .collect()
}

#[derive(Serialize)]
struct Found {
    titles: Vec<Title>,
    season: Option<u32>,
    episode: Option<u32>,
}

#[tauri::command(async)]
fn find(query: String) -> Result<Found, String> {
    let q = Query::parse(&query);
    let titles = subtitles::search(&q).map_err(|e| format!("{e:#}"))?;
    Ok(Found {
        titles,
        season: q.season,
        episode: q.episode,
    })
}

#[tauri::command(async)]
fn pick_files(app: AppHandle) -> Vec<PathBuf> {
    app.dialog()
        .file()
        .add_filter("Subtitles", &["srt", "vtt"])
        .blocking_pick_files()
        .into_iter()
        .flatten()
        .filter_map(|f| f.into_path().ok())
        .collect()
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
}

#[tauri::command]
fn start(app: AppHandle, state: State<App>, args: Start) -> Result<(), String> {
    let lang = |c: &str| language::find(c).ok_or(format!("unknown language {c}"));
    let req = Request {
        title: args.title,
        season: args.season,
        episode: args.episode,
        files: args.files,
        spoken: lang(&args.spoken)?,
        show: lang(&args.show)?,
        captions: args.captions,
        colours: args.colours,
    };
    let run = state.run.fetch_add(1, Ordering::SeqCst) + 1;
    retire(state.live.lock().unwrap().take());
    if let (Some(o), Some(main)) = (app.get_webview_window("overlay"), app.get_webview_window("main")) {
        place_overlay(&o, &main);
        let _ = o.show();
        // Only after showing: GTK has no window to apply this to before that.
        let _ = o.set_ignore_cursor_events(true);
        // Showing or moving the window can reset these.
        #[cfg(target_os = "macos")]
        float_above_everything(&o);
    }
    let current = state.run.clone();
    let handle = app.clone();
    let live = Live::start(req, Source::System, move |u| {
        if current.load(Ordering::SeqCst) != run {
            return;
        }
        match u {
            Update::Subtitle { .. } => {
                let _ = handle.emit_to("overlay", "subtitle", &u);
            }
            _ => {
                if matches!(u, Update::Stopped { .. }) {
                    if let Some(o) = handle.get_webview_window("overlay") {
                        let _ = o.hide();
                    }
                }
                let _ = handle.emit_to("main", "update", &u);
            }
        }
    });
    *state.live.lock().unwrap() = Some(live);
    Ok(())
}

/// Shutting down can wait on a download or a recognition pass; do it elsewhere.
fn retire(live: Option<Live>) {
    if let Some(l) = live {
        std::thread::spawn(move || drop(l));
    }
}

#[tauri::command]
fn stop(app: AppHandle, state: State<App>) {
    state.run.fetch_add(1, Ordering::SeqCst);
    retire(state.live.lock().unwrap().take());
    if let Some(o) = app.get_webview_window("overlay") {
        let _ = o.hide();
    }
    let _ = app.emit_to("main", "update", Update::Stopped { error: None });
}

#[tauri::command]
fn nudge(app: AppHandle, state: State<App>, seconds: f64) {
    if let Some(l) = state.live.lock().unwrap().as_ref() {
        let _ = app.emit_to("main", "nudged", l.nudge(seconds));
    }
}

#[tauri::command]
fn captions(state: State<App>, mode: CaptionMode) {
    if let Some(l) = state.live.lock().unwrap().as_ref() {
        l.set_captions(mode);
    }
}

#[tauri::command]
fn colours(state: State<App>, on: bool) {
    if let Some(l) = state.live.lock().unwrap().as_ref() {
        l.set_colours(on);
    }
}

/// Across the bottom of whichever screen the main window is on.
fn place_overlay(overlay: &WebviewWindow, main: &WebviewWindow) {
    let Some(m) = main
        .current_monitor()
        .ok()
        .flatten()
        .or(main.primary_monitor().ok().flatten())
    else {
        return;
    };
    let size = m.size().to_logical::<f64>(m.scale_factor());
    let height = (size.height * 0.45).round();
    let _ = overlay.set_size(LogicalSize::new(size.width, height));
    let y = m.position().y + m.size().height as i32 - (height * m.scale_factor()) as i32;
    let _ = overlay.set_position(PhysicalPosition::new(m.position().x, y));
}

/// Float above other apps, including ones in full screen. macOS only lets a
/// panel join another app's full-screen space, so turn the window into one.
#[cfg(target_os = "macos")]
fn float_above_everything(w: &WebviewWindow) {
    let window = w.clone();
    let _ = w.run_on_main_thread(move || {
        use objc2::{class, msg_send, runtime::AnyObject};
        // canJoinAllSpaces | stationary | ignoresCycle | fullScreenAuxiliary
        const BEHAVIOR: usize = 1 | (1 << 4) | (1 << 6) | (1 << 8);
        const NONACTIVATING_PANEL: usize = 1 << 7;
        const SCREEN_SAVER_LEVEL: isize = 1000;
        let Ok(ns) = window.ns_window() else { return };
        // SAFETY: Tauri returns a live NSWindow and this is the main thread.
        // NSPanel adds no storage of its own that code here relies on, and the
        // overlay never takes focus, so Tauri's key-window overrides are moot.
        unsafe {
            let ns = ns as *mut AnyObject;
            // Not `AnyObject::set_class`: it rejects Tauri's larger subclass.
            objc2::ffi::object_setClass(ns, class!(NSPanel));
            let _: () = msg_send![ns, setStyleMask: NONACTIVATING_PANEL];
            let _: () = msg_send![ns, setFloatingPanel: true];
            let _: () = msg_send![ns, setHidesOnDeactivate: false];
            let _: () = msg_send![ns, setLevel: SCREEN_SAVER_LEVEL];
            let _: () = msg_send![ns, setCollectionBehavior: BEHAVIOR];
        }
    });
}

fn show_main(app: &AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.unminimize();
        let _ = w.show();
        let _ = w.set_focus();
    }
}

fn main() {
    tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _, _| show_main(app)))
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_global_shortcut::Builder::new().build())
        .manage(App::default())
        .invoke_handler(tauri::generate_handler![
            languages, find, pick_files, start, stop, nudge, captions, colours
        ])
        .setup(|app| {
            #[cfg(target_os = "macos")]
            if let Some(o) = app.get_webview_window("overlay") {
                float_above_everything(&o);
            }

            let open = MenuItem::with_id(app, "open", "Open Cuelock", true, None::<&str>)?;
            let halt = MenuItem::with_id(app, "stop", "Stop subtitles", true, None::<&str>)?;
            let quit = MenuItem::with_id(app, "quit", "Quit", true, None::<&str>)?;
            let menu = Menu::with_items(app, &[&open, &halt, &quit])?;
            let mut tray = TrayIconBuilder::with_id("tray").tooltip("Cuelock").menu(&menu);
            tray = if cfg!(target_os = "macos") {
                tray.icon_templated(tauri::include_image!("icons/tray.png"))
            } else {
                tray.icon(app.default_window_icon().cloned().expect("bundled icon"))
            };
            tray.on_menu_event(|app, e| match e.id().as_ref() {
                "open" => show_main(app),
                "stop" => stop(app.clone(), app.state()),
                "quit" => app.exit(0),
                _ => {}
            })
            .build(app)?;

            let earlier = Shortcut::new(Some(Modifiers::ALT | Modifiers::SHIFT), Code::Period);
            let later = Shortcut::new(Some(Modifiers::ALT | Modifiers::SHIFT), Code::Comma);
            for (key, step) in [(earlier, 0.2), (later, -0.2)] {
                // Another app may own the shortcut; the buttons still work.
                let _ = app.global_shortcut().on_shortcut(key, move |app, _, e| {
                    if e.state == ShortcutState::Pressed {
                        nudge(app.clone(), app.state(), step);
                    }
                });
            }
            show_main(app.handle());
            Ok(())
        })
        .on_window_event(|w, e| {
            if let (WindowEvent::CloseRequested { api, .. }, "main") = (e, w.label()) {
                // Keep subtitles running from the tray. Some Linux desktops
                // have no tray, so closing there quits.
                if cfg!(target_os = "linux") {
                    w.app_handle().exit(0);
                } else {
                    api.prevent_close();
                    let _ = w.hide();
                }
            }
        })
        .build(tauri::generate_context!())
        .expect("could not start Cuelock")
        .run(|_app, _event| {
            // Clicking the Dock icon brings back a closed settings window.
            #[cfg(target_os = "macos")]
            if let tauri::RunEvent::Reopen { .. } = _event {
                show_main(_app);
            }
        });
}
