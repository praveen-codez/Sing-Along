//! Sing-Along: synced lyrics for whatever is playing on Windows.

#[cfg(windows)]
pub mod audio;
pub mod lyrics;
pub mod onset;
pub mod player;
pub mod settings;
pub mod sync;
pub mod tracker;

use std::time::Duration;

/// Shifts a playback position by a user offset in milliseconds
/// (positive shows lines earlier).
pub fn apply_offset(pos: Duration, offset_ms: i64) -> Duration {
    if offset_ms >= 0 {
        pos + Duration::from_millis(offset_ms as u64)
    } else {
        pos.saturating_sub(Duration::from_millis(offset_ms.unsigned_abs()))
    }
}

/// "SpotifyAB.SpotifyMusic_zpdnekdrzrea0!Spotify" -> "Spotify", "chrome.exe" -> "chrome".
pub fn short_app(id: &str) -> &str {
    let id = id.rsplit('!').next().unwrap_or(id);
    id.strip_suffix(".exe").unwrap_or(id)
}

/// `--offset <ms>` from the command line, default 0.
pub fn offset_from_args() -> i64 {
    let args: Vec<String> = std::env::args().collect();
    args.iter()
        .position(|a| a == "--offset")
        .and_then(|i| args.get(i + 1))
        .and_then(|v| v.parse().ok())
        .unwrap_or(0)
}
