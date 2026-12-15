//! Sing-Along overlay: a translucent, click-through lyrics bar that sits on
//! top of everything and follows the song playing in Spotify, YouTube Music
//! or any other app in the Windows media flyout.

// No console window behind the overlay in release builds.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

#[cfg(windows)]
mod native;

#[cfg(windows)]
fn main() {
    use native::log;
    log::start();
    // Without a console, a crash would be silent: log it and say so.
    std::panic::set_hook(Box::new(|info| {
        log::log(format!("crashed: {info}"));
        error_box(&format!("Sing-Along crashed:\n\n{info}"));
    }));
    if let Err(e) = native::run() {
        log::log(format!("could not start: {e}"));
        error_box(&format!("Sing-Along could not start:\n\n{e}"));
    }
}

#[cfg(windows)]
fn error_box(text: &str) {
    use windows::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_OK, MessageBoxW};
    use windows::core::{HSTRING, w};
    unsafe {
        MessageBoxW(
            None,
            &HSTRING::from(text),
            w!("Sing-Along"),
            MB_OK | MB_ICONERROR,
        );
    }
}

#[cfg(not(windows))]
fn main() {
    eprintln!("The Sing-Along overlay only runs on Windows for now.");
}
