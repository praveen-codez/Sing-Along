//! Terminal version (the step 1 prototype): prints the previous, current
//! and next lyric line. Run with `cargo run --release --bin cli`.

use std::io::Write;
use std::thread;
use std::time::Duration;

use anyhow::Result;
use sing_along::player::NowPlaying;
use sing_along::tracker::{LyricsState, RETRY_AFTER, Snapshot, Tracker};
use sing_along::{apply_offset, offset_from_args, short_app};

const TICK: Duration = Duration::from_millis(50);

fn main() -> Result<()> {
    let offset_ms = offset_from_args();
    let mut tracker = Tracker::new()?;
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
        let frame = match tracker.poll() {
            Snapshot::Playing { np, lyrics } => render(&np, &lyrics, offset_ms),
            Snapshot::Nothing => {
                "Nothing is playing. Start a song in Spotify or YouTube Music.".into()
            }
            Snapshot::PlayerError(e) => format!("Could not read the media session: {e}"),
        };
        if frame != last_frame {
            // Go home, write each line clearing its leftover end, then clear below.
            let body = frame.replace('\n', "\x1b[K\n");
            print!("\x1b[H{body}\x1b[K\x1b[J");
            let _ = std::io::stdout().flush();
            last_frame = frame;
        }
        thread::sleep(TICK);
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

fn fmt_time(d: Duration) -> String {
    let s = d.as_secs();
    format!("{}:{:02}", s / 60, s % 60)
}
