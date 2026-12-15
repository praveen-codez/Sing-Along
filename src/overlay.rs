//! The Tauri overlay window, tray icon and the loop that feeds the page.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use serde::Serialize;
use sing_along::audio;
use sing_along::tracker::{LyricsState, Snapshot, Tracker};
use sing_along::{apply_offset, offset_from_args, short_app};
use tauri::menu::{CheckMenuItem, Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::TrayIconBuilder;
use tauri::{AppHandle, Emitter, Listener, Manager, PhysicalPosition, WebviewWindow};

const TICK: Duration = Duration::from_millis(100);

/// Sent when the song or its lyrics change.
#[derive(Serialize, Clone, PartialEq)]
struct TrackEvent {
    title: String,
    artist: String,
    app: String,
    /// "idle", "loading", "ready", "instrumental", "not_found" or "error".
    status: &'static str,
    message: String,
    lines: Vec<LineEvent>,
}

#[derive(Serialize, Clone, PartialEq)]
struct LineEvent {
    /// Start and end of the sung part, in milliseconds.
    t: u64,
    end: u64,
    text: String,
    /// Word start times; real ones when `synced`, otherwise estimated.
    words: Vec<WordEvent>,
    synced: bool,
}

#[derive(Serialize, Clone, PartialEq)]
struct WordEvent {
    t: u64,
    text: String,
}

/// Experimental "listen to the audio" mode: the capture, while it runs,
/// and where it sends vocal onsets.
struct AudioMode {
    listener: Mutex<Option<audio::Listener>>,
    onsets: Mutex<Sender<Instant>>,
    on: AtomicBool,
}

#[derive(Serialize, Clone)]
struct AudioModeEvent {
    on: bool,
    error: Option<String>,
}

/// Sent every tick so the page can keep its clock in step with the player.
#[derive(Serialize, Clone)]
struct ClockEvent {
    position_ms: u64,
    playing: bool,
}

pub fn run() {
    tauri::Builder::default()
        .setup(|app| {
            let window = app
                .get_webview_window("overlay")
                .expect("overlay window is defined in tauri.conf.json");
            place_overlay(&window);
            // Clicks and scrolls go straight through to whatever is underneath.
            window.set_ignore_cursor_events(true)?;
            window.show()?;

            let (tx, rx) = mpsc::channel();
            app.manage(AudioMode {
                listener: Mutex::new(None),
                onsets: Mutex::new(tx),
                on: AtomicBool::new(false),
            });
            build_tray(app.handle())?;

            let handle = app.handle().clone();
            thread::spawn(move || follow_player(handle, rx));
            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("error while running Sing-Along");
}

/// Centres the overlay near the bottom of the main screen, above the taskbar.
fn place_overlay(window: &WebviewWindow) {
    let Ok(Some(monitor)) = window.primary_monitor() else {
        return;
    };
    let Ok(size) = window.outer_size() else {
        return;
    };
    let area = monitor.work_area();
    let x = area.position.x + (area.size.width as i32 - size.width as i32) / 2;
    let margin = (40.0 * monitor.scale_factor()) as i32;
    let y = area.position.y + area.size.height as i32 - size.height as i32 - margin;
    let _ = window.set_position(PhysicalPosition::new(x, y));
}

fn build_tray(app: &AppHandle) -> tauri::Result<()> {
    let toggle = MenuItem::with_id(app, "toggle", "Hide lyrics", true, None::<&str>)?;
    let listen = CheckMenuItem::with_id(
        app,
        "listen",
        "Listen to the music for word timing (experimental)",
        true,
        false,
        None::<&str>,
    )?;
    let quit = MenuItem::with_id(app, "quit", "Quit Sing-Along", true, None::<&str>)?;
    let sep = PredefinedMenuItem::separator(app)?;
    let menu = Menu::with_items(app, &[&toggle, &listen, &sep, &quit])?;

    let mut tray = TrayIconBuilder::with_id("main")
        .tooltip("Sing-Along")
        .menu(&menu)
        .on_menu_event(move |app, event| match event.id.as_ref() {
            "toggle" => {
                if let Some(w) = app.get_webview_window("overlay") {
                    let visible = w.is_visible().unwrap_or(true);
                    let _ = if visible { w.hide() } else { w.show() };
                    let _ = toggle.set_text(if visible {
                        "Show lyrics"
                    } else {
                        "Hide lyrics"
                    });
                }
            }
            "listen" => {
                let want = listen.is_checked().unwrap_or(false);
                let event = set_audio_mode(app, want);
                let _ = listen.set_checked(event.on);
                let _ = app.emit("audio-mode", event);
            }
            "quit" => app.exit(0),
            _ => {}
        });
    if let Some(icon) = app.default_window_icon() {
        tray = tray.icon(icon.clone());
    }
    tray.build(app)?;
    Ok(())
}

/// Starts or stops listening to the PC's sound output.
fn set_audio_mode(app: &AppHandle, on: bool) -> AudioModeEvent {
    let state = app.state::<AudioMode>();
    let mut listener = state.listener.lock().unwrap();
    let mut error = None;
    if on && listener.is_none() {
        let tx = state.onsets.lock().unwrap().clone();
        match audio::Listener::start(tx) {
            Ok(l) => *listener = Some(l),
            Err(e) => error = Some(format!("{e:#}")),
        }
    } else if !on {
        *listener = None; // dropping it stops the capture
    }
    let on = listener.is_some();
    state.on.store(on, Ordering::Relaxed);
    AudioModeEvent { on, error }
}

/// Polls the media session and pushes changes to the overlay page.
fn follow_player(app: AppHandle, onsets: Receiver<Instant>) {
    let offset_ms = offset_from_args();
    // The page asks for a full resend when it (re)loads, so it never misses
    // the current song.
    let resend = Arc::new(AtomicBool::new(true));
    let flag = resend.clone();
    app.listen("overlay-ready", move |_| {
        flag.store(true, Ordering::Relaxed)
    });

    let mut tracker = match Tracker::new() {
        Ok(t) => t,
        Err(e) => {
            let error = idle(format!("Can't read the media session: {e:#}"));
            loop {
                if resend.swap(false, Ordering::Relaxed) {
                    let _ = app.emit("track", &error);
                }
                thread::sleep(TICK);
            }
        }
    };

    let mut last: Option<TrackEvent> = None;
    loop {
        if resend.swap(false, Ordering::Relaxed) {
            last = None;
            let on = app.state::<AudioMode>().on.load(Ordering::Relaxed);
            let _ = app.emit("audio-mode", AudioModeEvent { on, error: None });
        }
        let heard: Vec<Instant> = onsets.try_iter().collect();
        let (track, clock) = match tracker.poll() {
            Snapshot::Nothing => (idle(String::new()), None),
            Snapshot::PlayerError(e) => (idle(e), None),
            Snapshot::Playing { np, lyrics } => {
                let (status, message, lines) = match &lyrics {
                    LyricsState::Loading => ("loading", String::new(), vec![]),
                    LyricsState::Instrumental => ("instrumental", String::new(), vec![]),
                    LyricsState::NotFound => ("not_found", String::new(), vec![]),
                    LyricsState::Error(e, _) => ("error", e.clone(), vec![]),
                    LyricsState::Ready(l) => (
                        "ready",
                        String::new(),
                        l.lines
                            .iter()
                            .map(|x| LineEvent {
                                t: ms(x.start),
                                end: ms(x.end),
                                text: x.text.clone(),
                                words: x
                                    .words
                                    .iter()
                                    .map(|w| WordEvent {
                                        t: ms(w.start),
                                        text: w.text.clone(),
                                    })
                                    .collect(),
                                synced: x.word_synced,
                            })
                            .collect(),
                    ),
                };
                let track = TrackEvent {
                    title: np.title.clone(),
                    artist: np.artist.clone(),
                    app: short_app(&np.app).to_string(),
                    status,
                    message,
                    lines,
                };
                let pos = apply_offset(np.position, offset_ms);
                if np.playing && !heard.is_empty() {
                    // Turn the moment each onset was heard into a song position.
                    let now = Instant::now();
                    let at: Vec<u64> = heard
                        .iter()
                        .map(|t| ms(pos.saturating_sub(now.saturating_duration_since(*t))))
                        .collect();
                    let _ = app.emit("onsets", at);
                }
                let clock = ClockEvent {
                    position_ms: ms(pos),
                    playing: np.playing,
                };
                (track, Some(clock))
            }
        };
        if last.as_ref() != Some(&track) {
            let _ = app.emit("track", &track);
            last = Some(track);
        }
        if let Some(clock) = clock {
            let _ = app.emit("clock", clock);
        }
        thread::sleep(TICK);
    }
}

fn idle(message: String) -> TrackEvent {
    TrackEvent {
        title: String::new(),
        artist: String::new(),
        app: String::new(),
        status: "idle",
        message,
        lines: vec![],
    }
}

fn ms(d: Duration) -> u64 {
    d.as_millis() as u64
}
