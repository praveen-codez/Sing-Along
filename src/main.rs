//! Step 1 prototype: follow the playing song and print its synced lyrics
//! in the terminal. The overlay window comes in step 2.

mod lyrics;
mod player;

use std::collections::HashMap;
use std::io::Write;
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use anyhow::Result;
use lyrics::{Fetched, Lyrics, TrackQuery};
use player::{NowPlaying, Player};

const TICK: Duration = Duration::from_millis(50);
/// After a failed lookup, wait this long before trying the same song again.
const RETRY_AFTER: Duration = Duration::from_secs(30);

enum LyricsState {
    Loading,
    Ready(Lyrics),
    Instrumental,
    NotFound,
    Error(String, Instant),
}

fn main() -> Result<()> {
    let offset_ms = parse_offset();
    let player = Player::new()?;
    let (tx, rx) = mpsc::channel::<(TrackQuery, LyricsState)>();

    let mut cache: HashMap<TrackQuery, LyricsState> = HashMap::new();
    let mut last_frame = String::new();

    // Draw on the terminal's alternate screen (like vim or htop), so redraws
    // replace each other instead of piling up in the scrollback.
    print!("\x1b[?1049h\x1b[?25l");
    // On Ctrl+C, show the cursor again and return to the normal screen.
    ctrlc::set_handler(|| {
        print!("\x1b[?25h\x1b[?1049l");
        let _ = std::io::stdout().flush();
        std::process::exit(0);
    })?;

    loop {
        while let Ok((q, state)) = rx.try_recv() {
            cache.insert(q, state);
        }

        let frame = match player.now_playing() {
            Ok(Some(np)) => {
                let q = query_for(&np);
                let stale = match cache.get(&q) {
                    None => true,
                    Some(LyricsState::Error(_, at)) => at.elapsed() >= RETRY_AFTER,
                    Some(_) => false,
                };
                if stale {
                    cache.insert(q.clone(), LyricsState::Loading);
                    let (tx, q2) = (tx.clone(), q.clone());
                    thread::spawn(move || {
                        let q = q2;
                        let state = match lyrics::fetch(&q) {
                            Ok(Fetched::Synced(l)) => LyricsState::Ready(l),
                            Ok(Fetched::Instrumental) => LyricsState::Instrumental,
                            Ok(Fetched::NotFound) => LyricsState::NotFound,
                            Err(e) => LyricsState::Error(format!("{e:#}"), Instant::now()),
                        };
                        let _ = tx.send((q, state));
                    });
                }
                render(&np, &cache[&q], offset_ms)
            }
            Ok(None) => "Nothing is playing. Start a song in Spotify or YouTube Music.".into(),
            Err(e) => format!("Could not read the media session: {e:#}"),
        };

        if frame != last_frame {
            // Redraw only when something changed: go home, write each line
            // clearing its leftover end, then clear anything below.
            let body = frame.replace('\n', "\x1b[K\n");
            print!("\x1b[H{body}\x1b[K\x1b[J");
            let _ = std::io::stdout().flush();
            last_frame = frame;
        }
        thread::sleep(TICK);
    }
}

fn query_for(np: &NowPlaying) -> TrackQuery {
    TrackQuery {
        title: np.title.clone(),
        artist: np.artist.clone(),
        album: np.album.clone(),
        duration_secs: np.duration.map(|d| d.as_secs_f64().round() as u64),
    }
}

fn render(np: &NowPlaying, state: &LyricsState, offset_ms: i64) -> String {
    let status = if np.playing { "playing" } else { "paused" };
    let mut out = format!(
        "\x1b[1m{}\x1b[0m - {}  [{} {}]  ({})\n\n",
        np.title,
        np.artist,
        fmt_time(np.position),
        status,
        short_app(&np.app),
    );
    match state {
        LyricsState::Loading => out.push_str("Looking up lyrics..."),
        LyricsState::Instrumental => out.push_str("(instrumental)"),
        LyricsState::NotFound => out.push_str("No synced lyrics found for this song."),
        LyricsState::Error(e, at) => out.push_str(&format!(
            "Lyrics lookup failed: {e}\nRetrying in {}s.",
            RETRY_AFTER.saturating_sub(at.elapsed()).as_secs()
        )),
        LyricsState::Ready(l) => {
            let pos = apply_offset(np.position, offset_ms);
            let cur = l.index_at(pos);
            let line = |i: usize| l.lines.get(i).map(|x| x.text.as_str()).unwrap_or("");
            let shown = |t: &str| {
                if t.is_empty() {
                    "♪".to_string()
                } else {
                    t.to_string()
                }
            };
            match cur {
                None => {
                    out.push_str("\x1b[2m♪ intro ♪\x1b[0m\n\n");
                    out.push_str(&format!("\x1b[2m{}\x1b[0m\n", shown(line(0))));
                }
                Some(i) => {
                    if i > 0 {
                        out.push_str(&format!("\x1b[2m{}\x1b[0m\n", shown(line(i - 1))));
                    } else {
                        out.push('\n');
                    }
                    out.push_str(&format!("\x1b[1;36m> {}\x1b[0m\n", shown(line(i))));
                    out.push_str(&format!("\x1b[2m{}\x1b[0m\n", shown(line(i + 1))));
                }
            }
        }
    }
    out.push('\n');
    out
}

fn apply_offset(pos: Duration, offset_ms: i64) -> Duration {
    if offset_ms >= 0 {
        pos + Duration::from_millis(offset_ms as u64)
    } else {
        pos.saturating_sub(Duration::from_millis(offset_ms.unsigned_abs()))
    }
}

fn fmt_time(d: Duration) -> String {
    let s = d.as_secs();
    format!("{}:{:02}", s / 60, s % 60)
}

/// "SpotifyAB.SpotifyMusic_zpdnekdrzrea0!Spotify" -> "Spotify", "chrome.exe" -> "chrome".
fn short_app(id: &str) -> &str {
    let id = id.rsplit('!').next().unwrap_or(id);
    id.strip_suffix(".exe").unwrap_or(id)
}

/// `--offset <ms>` shifts lyrics earlier (positive) or later (negative).
fn parse_offset() -> i64 {
    let args: Vec<String> = std::env::args().collect();
    args.iter()
        .position(|a| a == "--offset")
        .and_then(|i| args.get(i + 1))
        .and_then(|v| v.parse().ok())
        .unwrap_or(0)
}
