//! The overlay as a plain Win32 app: one layered, click-through window,
//! a tray icon with a settings menu, and a timer that redraws only while
//! something on screen is moving.

pub mod log;
mod model;
mod render;

use std::cell::RefCell;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MONITOR_DEFAULTTOPRIMARY, MONITORINFO, MonitorFromPoint,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, RegisterHotKey,
};
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{PCWSTR, w};

use model::{Model, Shared, Status};
use render::{Content, FillTo, Renderer};
use sing_along::audio;
use sing_along::settings::{Background, Position, Settings, Size};
use sing_along::sync::{self, Fill};

const WM_TRAY: u32 = WM_APP + 1;
const TIMER_ID: usize = 1;
const HOTKEY_MENU: i32 = 1;
/// Frame interval while lyrics are moving (~30 fps is smooth for a fill).
const FAST_MS: u32 = 33;
/// Check interval while nothing moves (paused, idle, hidden).
const SLOW_MS: u32 = 250;
/// How long "no lyrics found" stays up.
const NOTICE_MS: u128 = 5000;

// Tray menu commands.
const CMD_TOGGLE: usize = 1;
const CMD_POS_BOTTOM: usize = 10;
const CMD_POS_TOP: usize = 11;
const CMD_SIZE_SMALL: usize = 20;
const CMD_SIZE_MEDIUM: usize = 21;
const CMD_SIZE_LARGE: usize = 22;
const CMD_BG_NONE: usize = 30;
const CMD_BG_LIGHT: usize = 31;
const CMD_BG_MEDIUM: usize = 32;
const CMD_BG_DARK: usize = 33;
const CMD_EARLIER: usize = 40;
const CMD_LATER: usize = 41;
const CMD_RESET_TIMING: usize = 42;
const CMD_AUDIO: usize = 50;
const CMD_QUIT: usize = 99;

/// How much one "earlier/later" click moves the lyrics.
const OFFSET_STEP_MS: i64 = 250;

struct App {
    hwnd: HWND,
    renderer: Renderer,
    model: Shared,
    settings: Settings,
    offset: Arc<AtomicI64>,
    onset_tx: Sender<Instant>,
    listener: Option<audio::Listener>,
    audio_error: Option<String>,
    tray_icon: HICON,
    tray_added: bool,
    tray_retry_at: Instant,
    taskbar_created: u32,
    origin: POINT,
    timer_ms: u32,
    seen_version: u64,
    version_at: Instant,
}

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
}

fn with_app<R>(f: impl FnOnce(&mut App) -> R) -> Option<R> {
    APP.with(|a| a.try_borrow_mut().ok().and_then(|mut a| a.as_mut().map(f)))
}

pub fn run() -> windows::core::Result<()> {
    unsafe {
        log::log("starting");
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let instance = GetModuleHandleW(None)?;
        let class = w!("SingAlongOverlay");
        let wc = WNDCLASSW {
            lpfnWndProc: Some(wndproc),
            hInstance: instance.into(),
            lpszClassName: class,
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            ..Default::default()
        };
        RegisterClassW(&wc);
        // Layered + transparent: drawn with per-pixel alpha, and every click
        // goes to the window underneath. No taskbar button, never takes focus.
        let hwnd = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            class,
            w!("Sing-Along"),
            WS_POPUP,
            0,
            0,
            10,
            10,
            None,
            None,
            Some(instance.into()),
            None,
        )?;

        log::log(format!("window created: {hwnd:?}"));
        // Ctrl+Alt+L opens the settings menu, in case the tray icon is hidden.
        match RegisterHotKey(
            Some(hwnd),
            HOTKEY_MENU,
            MOD_CONTROL | MOD_ALT | MOD_NOREPEAT,
            'L' as u32,
        ) {
            Ok(()) => log::log("hotkey Ctrl+Alt+L registered"),
            Err(e) => log::log(format!("hotkey Ctrl+Alt+L not available: {e}")),
        }

        let settings = Settings::load();
        let offset = Arc::new(AtomicI64::new(
            settings.offset_ms + sing_along::offset_from_args(),
        ));
        let model: Shared = Arc::new(Mutex::new(Model::default()));
        let (onset_tx, onset_rx) = mpsc::channel();
        model::spawn_follower(model.clone(), offset.clone(), onset_rx);

        let app = App {
            hwnd,
            renderer: Renderer::new().inspect_err(|e| log::log(format!("renderer failed: {e}")))?,
            model,
            settings,
            offset,
            onset_tx,
            listener: None,
            audio_error: None,
            tray_icon: load_icon(),
            tray_added: false,
            tray_retry_at: Instant::now(),
            taskbar_created: RegisterWindowMessageW(w!("TaskbarCreated")),
            origin: POINT::default(),
            timer_ms: 0,
            seen_version: u64::MAX,
            version_at: Instant::now(),
        };
        log::log("renderer ready");
        APP.with(|a| *a.borrow_mut() = Some(app));
        with_app(|app| {
            app.place();
            app.add_tray();
            if app.settings.audio_mode {
                app.set_audio(true);
            }
            if !app.settings.hidden {
                let _ = ShowWindow(app.hwnd, SW_SHOWNOACTIVATE);
            }
            app.set_timer(FAST_MS);
        });

        log::log("running");
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        with_app(|app| app.remove_tray());
        APP.with(|a| a.borrow_mut().take());
    }
    Ok(())
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_TIMER => {
            with_app(|app| app.frame());
            LRESULT(0)
        }
        WM_HOTKEY => {
            if wparam.0 as i32 == HOTKEY_MENU {
                show_menu(hwnd);
            }
            LRESULT(0)
        }
        WM_TRAY => {
            let event = (lparam.0 & 0xffff) as u32;
            if event == WM_RBUTTONUP || event == WM_LBUTTONUP || event == WM_CONTEXTMENU {
                show_menu(hwnd);
            }
            LRESULT(0)
        }
        WM_DISPLAYCHANGE | WM_DPICHANGED | WM_SETTINGCHANGE => {
            with_app(|app| app.place());
            LRESULT(0)
        }
        WM_DESTROY => {
            unsafe { PostQuitMessage(0) };
            LRESULT(0)
        }
        _ => {
            // Explorer restarted: put the tray icon back.
            let restarted = with_app(|app| app.taskbar_created == msg).unwrap_or(false);
            if restarted {
                with_app(|app| {
                    app.tray_added = false;
                    app.add_tray();
                });
                return LRESULT(0);
            }
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
    }
}

/// The tray icon is embedded in the exe (no resource compiler needed).
fn load_icon() -> HICON {
    const ICO: &[u8] = include_bytes!("../../icons/icon.ico");
    let want = unsafe { GetSystemMetrics(SM_CXSMICON) }.max(16) as u32;
    // ICO directory: 6-byte header, then 16-byte entries.
    let count = u16::from_le_bytes([ICO[4], ICO[5]]) as usize;
    let mut best: Option<(u32, &[u8])> = None;
    for i in 0..count {
        let e = &ICO[6 + i * 16..6 + (i + 1) * 16];
        let size = if e[0] == 0 { 256 } else { e[0] as u32 };
        let len = u32::from_le_bytes([e[8], e[9], e[10], e[11]]) as usize;
        let off = u32::from_le_bytes([e[12], e[13], e[14], e[15]]) as usize;
        let Some(data) = ICO.get(off..off + len) else {
            continue;
        };
        let better = match best {
            None => true,
            // Smallest image that is at least the wanted size.
            Some((b, _)) => (size >= want && (b < want || size < b)) || (b < want && size > b),
        };
        if better {
            best = Some((size, data));
        }
    }
    best.and_then(|(_, data)| unsafe {
        CreateIconFromResourceEx(
            data,
            true,
            0x0003_0000,
            want as i32,
            want as i32,
            LR_DEFAULTCOLOR,
        )
        .ok()
    })
    .unwrap_or_else(|| unsafe { LoadIconW(None, IDI_APPLICATION).unwrap_or_default() })
}

impl App {
    fn tray_data(&self) -> NOTIFYICONDATAW {
        let mut nid = NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.hwnd,
            uID: 1,
            uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
            uCallbackMessage: WM_TRAY,
            hIcon: self.tray_icon,
            ..Default::default()
        };
        let tip: Vec<u16> = "Sing-Along".encode_utf16().collect();
        nid.szTip[..tip.len()].copy_from_slice(&tip);
        nid
    }

    /// Adds the tray icon. Windows can refuse while Explorer is still
    /// starting (e.g. right after sign-in), so `frame` retries until it works.
    fn add_tray(&mut self) {
        if self.tray_added {
            return;
        }
        self.tray_retry_at = Instant::now();
        unsafe {
            let mut nid = self.tray_data();
            let ok = Shell_NotifyIconW(NIM_ADD, &nid).as_bool()
                // Already there (e.g. after a crash): update it instead.
                || Shell_NotifyIconW(NIM_MODIFY, &nid).as_bool();
            if !ok {
                log::log(format!("tray icon not added yet: {:?}", GetLastError()));
                return;
            }
            self.tray_added = true;
            nid.Anonymous.uVersion = NOTIFYICON_VERSION_4;
            let _ = Shell_NotifyIconW(NIM_SETVERSION, &nid);
            log::log("tray icon added");
            if !self.settings.welcomed {
                self.settings.welcomed = true;
                self.settings.save();
                self.balloon(
                    "Sing-Along is running",
                    "Right-click this icon for settings, or press Ctrl+Alt+L anywhere.",
                );
            }
        }
    }

    /// Shows a notification from the tray icon.
    fn balloon(&self, title: &str, text: &str) {
        let mut nid = self.tray_data();
        nid.uFlags = NIF_INFO;
        let t: Vec<u16> = title.encode_utf16().take(63).collect();
        nid.szInfoTitle[..t.len()].copy_from_slice(&t);
        let b: Vec<u16> = text.encode_utf16().take(255).collect();
        nid.szInfo[..b.len()].copy_from_slice(&b);
        nid.dwInfoFlags = NIIF_INFO;
        unsafe {
            let _ = Shell_NotifyIconW(NIM_MODIFY, &nid);
        }
    }

    fn remove_tray(&self) {
        unsafe {
            let _ = Shell_NotifyIconW(NIM_DELETE, &self.tray_data());
        }
    }

    fn set_timer(&mut self, ms: u32) {
        if self.timer_ms != ms {
            unsafe { SetTimer(Some(self.hwnd), TIMER_ID, ms, None) };
            self.timer_ms = ms;
        }
    }

    /// Sizes the window and puts it above the taskbar (or at the top).
    fn place(&mut self) {
        unsafe {
            let monitor = MonitorFromPoint(POINT::default(), MONITOR_DEFAULTTOPRIMARY);
            let mut info = MONITORINFO {
                cbSize: size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            let _ = GetMonitorInfoW(monitor, &mut info);
            let work = info.rcWork;
            let dpi = GetDpiForWindow(self.hwnd).max(96) as f32 / 96.0;
            let scale = dpi * self.settings.size.scale();
            let width = ((work.right - work.left) as f32 * 0.9).min(1600.0 * scale) as i32;
            let height = (200.0 * scale) as i32;
            let margin = (24.0 * dpi) as i32;
            let x = work.left + (work.right - work.left - width) / 2;
            let y = match self.settings.position {
                Position::Bottom => work.bottom - height - margin,
                Position::Top => work.top + margin,
            };
            self.origin = POINT { x, y };
            let _ = self.renderer.resize(width, height, scale);
        }
    }

    /// Builds what to show right now and draws it if it changed.
    fn frame(&mut self) {
        if !self.tray_added && self.tray_retry_at.elapsed().as_secs() >= 2 {
            self.add_tray();
        }
        let m = self.model.lock().unwrap();
        let ms = m.clock.now_ms();
        let playing = m.clock.playing();
        if m.version != self.seen_version {
            self.seen_version = m.version;
            self.version_at = Instant::now();
        }
        let since_change = self.version_at.elapsed().as_millis();
        let mut info = if m.title.is_empty() {
            String::new()
        } else {
            format!("{}  ·  {}", m.title, m.artist)
        };
        if self.listener.is_some() {
            info = if info.is_empty() {
                "🎧 listening".into()
            } else {
                format!("🎧  {info}")
            };
        }
        if let Some(e) = &self.audio_error {
            info = format!("Can't listen to the audio: {e}");
        }
        let mut content = Content {
            info,
            current: String::new(),
            word_offsets: vec![],
            current_dim: true,
            next: String::new(),
        };
        let mut fill = FillTo::Nothing;
        let mut visible = true;
        let mut moving = false;
        let mut key = m.version.wrapping_mul(1_000_003);
        match m.status {
            Status::Idle if m.message.is_empty() => visible = false,
            Status::Idle => {
                content.current = "Sing-Along can't see your music".into();
                content.next = m.message.clone();
            }
            Status::Loading => {
                content.current = "♪".into();
                content.next = "Finding lyrics…".into();
            }
            Status::Instrumental => content.current = "♪  instrumental  ♪".into(),
            Status::NotFound | Status::Error => {
                content.current = if m.status == Status::Error {
                    "Couldn't reach the lyrics service".into()
                } else {
                    "No synced lyrics for this song".into()
                };
                visible = since_change < NOTICE_MS;
            }
            Status::Ready => {
                let lyrics = m.lyrics.clone().unwrap_or_default();
                let lines = &lyrics.lines;
                match sync::line_at(lines, ms) {
                    None => {
                        content.current = "♪".into();
                        content.next = lines.first().map(|l| l.text.clone()).unwrap_or_default();
                    }
                    Some(i) => {
                        key = key.wrapping_add(i as u64 + 1);
                        let line = &lines[i];
                        content.next = lines.get(i + 1).map(|l| l.text.clone()).unwrap_or_default();
                        if line.words.is_empty() {
                            content.current = "♪".into();
                        } else {
                            content.current_dim = false;
                            let mut at = 0u32;
                            for w in &line.words {
                                content.word_offsets.push(at);
                                at += w.text.encode_utf16().count() as u32;
                                content.current.push_str(&w.text);
                            }
                            let starts =
                                sync::word_starts(line, self.listener.is_some(), &m.onsets);
                            fill = match sync::fill(line, starts.as_deref(), ms) {
                                Fill::None => FillTo::Nothing,
                                Fill::Whole => FillTo::All,
                                Fill::Word { word, progress } => FillTo::Word(word, progress),
                            };
                            moving = playing && matches!(fill, FillTo::Word(..));
                        }
                    }
                }
            }
        }
        drop(m);

        let hidden = self.settings.hidden;
        let visible = visible && !hidden;
        let settings = self.settings.clone();
        if self
            .renderer
            .draw(
                self.hwnd,
                self.origin,
                &content,
                fill,
                visible,
                &settings,
                key,
            )
            .is_err()
        {
            // Drawing surface lost: set it up again.
            self.place();
        }
        // Redraw often only while something moves or a line may change;
        // paused, idle or hidden, check four times a second.
        let fast = self.renderer.animating(visible) || (visible && (moving || playing));
        self.set_timer(if fast { FAST_MS } else { SLOW_MS });
    }

    fn set_audio(&mut self, on: bool) {
        self.audio_error = None;
        if on && self.listener.is_none() {
            match audio::Listener::start(self.onset_tx.clone()) {
                Ok(l) => self.listener = Some(l),
                Err(e) => self.audio_error = Some(format!("{e:#}")),
            }
        } else if !on {
            self.listener = None; // dropping it stops the capture
        }
        self.settings.audio_mode = self.listener.is_some();
    }

    fn apply(&mut self, cmd: usize) {
        let s = &mut self.settings;
        match cmd {
            CMD_TOGGLE => {
                s.hidden = !s.hidden;
                unsafe {
                    let _ = ShowWindow(
                        self.hwnd,
                        if s.hidden { SW_HIDE } else { SW_SHOWNOACTIVATE },
                    );
                }
            }
            CMD_POS_BOTTOM => s.position = Position::Bottom,
            CMD_POS_TOP => s.position = Position::Top,
            CMD_SIZE_SMALL => s.size = Size::Small,
            CMD_SIZE_MEDIUM => s.size = Size::Medium,
            CMD_SIZE_LARGE => s.size = Size::Large,
            CMD_BG_NONE => s.background = Background::None,
            CMD_BG_LIGHT => s.background = Background::Light,
            CMD_BG_MEDIUM => s.background = Background::Medium,
            CMD_BG_DARK => s.background = Background::Dark,
            CMD_EARLIER => s.offset_ms += OFFSET_STEP_MS,
            CMD_LATER => s.offset_ms -= OFFSET_STEP_MS,
            CMD_RESET_TIMING => s.offset_ms = 0,
            CMD_AUDIO => {
                let on = self.listener.is_none();
                self.set_audio(on);
            }
            CMD_QUIT => {
                unsafe {
                    let _ = DestroyWindow(self.hwnd);
                }
                return;
            }
            _ => return,
        }
        self.offset
            .store(self.settings.offset_ms, Ordering::Relaxed);
        self.settings.save();
        self.place();
        self.renderer_refresh();
    }

    /// Redraws now (e.g. after a background change).
    fn renderer_refresh(&mut self) {
        self.renderer.invalidate();
        self.frame();
    }
}

/// Builds the tray menu from the current settings, shows it, and applies
/// the choice. No borrow of the app is held while the menu is open, because
/// the menu runs its own message loop (timers keep drawing meanwhile).
fn show_menu(hwnd: HWND) {
    let Some((s, audio_on)) = with_app(|app| (app.settings.clone(), app.listener.is_some())) else {
        return;
    };
    let cmd = unsafe {
        let menu = CreatePopupMenu().unwrap_or_default();
        let item = |m: HMENU, id: usize, text: &str, checked: bool| {
            let wide: Vec<u16> = text.encode_utf16().chain(Some(0)).collect();
            let flags = if checked {
                MF_STRING | MF_CHECKED
            } else {
                MF_STRING
            };
            let _ = AppendMenuW(m, flags, id, PCWSTR(wide.as_ptr()));
        };
        let sub = |title: &str, items: &[(usize, &str, bool)]| {
            let m = CreatePopupMenu().unwrap_or_default();
            for &(id, text, checked) in items {
                item(m, id, text, checked);
            }
            let wide: Vec<u16> = title.encode_utf16().chain(Some(0)).collect();
            let _ = AppendMenuW(menu, MF_POPUP, m.0 as usize, PCWSTR(wide.as_ptr()));
        };

        item(
            menu,
            CMD_TOGGLE,
            if s.hidden {
                "Show lyrics"
            } else {
                "Hide lyrics"
            },
            false,
        );
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
        sub(
            "Position",
            &[
                (CMD_POS_BOTTOM, "Bottom", s.position == Position::Bottom),
                (CMD_POS_TOP, "Top", s.position == Position::Top),
            ],
        );
        sub(
            "Size",
            &[
                (CMD_SIZE_SMALL, "Small", s.size == Size::Small),
                (CMD_SIZE_MEDIUM, "Medium", s.size == Size::Medium),
                (CMD_SIZE_LARGE, "Large", s.size == Size::Large),
            ],
        );
        sub(
            "Background",
            &[
                (
                    CMD_BG_NONE,
                    "None (text only)",
                    s.background == Background::None,
                ),
                (CMD_BG_LIGHT, "Light", s.background == Background::Light),
                (CMD_BG_MEDIUM, "Medium", s.background == Background::Medium),
                (CMD_BG_DARK, "Dark", s.background == Background::Dark),
            ],
        );
        let timing = format!("Timing ({:+.2} s)", s.offset_ms as f64 / 1000.0);
        sub(
            &timing,
            &[
                (CMD_EARLIER, "Show lyrics 0.25 s earlier", false),
                (CMD_LATER, "Show lyrics 0.25 s later", false),
                (CMD_RESET_TIMING, "Reset", false),
            ],
        );
        item(
            menu,
            CMD_AUDIO,
            "Listen to the music for word timing (experimental)",
            audio_on,
        );
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
        item(menu, CMD_QUIT, "Quit Sing-Along", false);

        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);
        // Needed so the menu closes when you click elsewhere.
        let _ = SetForegroundWindow(hwnd);
        let cmd = TrackPopupMenu(
            menu,
            TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_NONOTIFY,
            pt.x,
            pt.y,
            None,
            hwnd,
            None,
        );
        let _ = DestroyMenu(menu);
        cmd.0 as usize
    };
    if cmd != 0 {
        with_app(|app| app.apply(cmd));
    }
}
