//! Sing-Along overlay: a translucent, click-through lyrics bar that sits on
//! top of everything and follows the song playing in Spotify, YouTube Music
//! or any other app in the Windows media flyout.

// No console window behind the overlay in release builds.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

#[cfg(windows)]
mod native;

fn main() {
    #[cfg(windows)]
    if let Err(e) = native::run() {
        eprintln!("Sing-Along could not start: {e}");
    }
    #[cfg(not(windows))]
    eprintln!("The Sing-Along overlay only runs on Windows for now.");
}
