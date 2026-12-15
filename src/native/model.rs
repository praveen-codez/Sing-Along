//! State shared between the background thread that follows the player and
//! the window thread that draws it.

use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::mpsc::Receiver;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use sing_along::lyrics::Lyrics;
use sing_along::sync::Clock;
use sing_along::tracker::{LyricsState, Snapshot, Tracker};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Idle,
    Loading,
    Ready,
    Instrumental,
    NotFound,
    Error,
}

pub struct Model {
    /// Bumped whenever the song, its lyrics or the status change.
    pub version: u64,
    pub status: Status,
    pub message: String,
    pub title: String,
    pub artist: String,
    pub lyrics: Option<Arc<Lyrics>>,
    pub clock: Clock,
    /// Vocal onsets heard in audio mode, as song positions in ms.
    pub onsets: Vec<u64>,
}

impl Default for Model {
    fn default() -> Self {
        Self {
            version: 0,
            status: Status::Idle,
            message: String::new(),
            title: String::new(),
            artist: String::new(),
            lyrics: None,
            clock: Clock::default(),
            onsets: Vec::new(),
        }
    }
}

pub type Shared = Arc<Mutex<Model>>;

const TICK: Duration = Duration::from_millis(100);

/// Polls the media session ten times a second and updates the model.
pub fn spawn_follower(model: Shared, offset_ms: Arc<AtomicI64>, onsets: Receiver<Instant>) {
    thread::spawn(move || {
        let mut tracker = match Tracker::new() {
            Ok(t) => t,
            Err(e) => {
                let mut m = model.lock().unwrap();
                m.message = format!("Can't read the media session: {e:#}");
                m.version += 1;
                return;
            }
        };
        let mut key = (String::new(), String::new(), Status::Idle, 0usize);
        loop {
            let snap = tracker.poll();
            let heard: Vec<Instant> = onsets.try_iter().collect();
            let offset = offset_ms.load(Ordering::Relaxed);
            let mut m = model.lock().unwrap();
            match snap {
                Snapshot::Nothing | Snapshot::PlayerError(_) => {
                    let msg = match snap {
                        Snapshot::PlayerError(e) => e,
                        _ => String::new(),
                    };
                    let new_key = (String::new(), msg.clone(), Status::Idle, 0);
                    if key != new_key {
                        key = new_key;
                        m.status = Status::Idle;
                        m.message = msg;
                        m.title.clear();
                        m.artist.clear();
                        m.lyrics = None;
                        m.onsets.clear();
                        m.version += 1;
                    }
                }
                Snapshot::Playing { np, lyrics } => {
                    let (status, message, lyr) = match lyrics {
                        LyricsState::Loading => (Status::Loading, String::new(), None),
                        LyricsState::Ready(l) => (Status::Ready, String::new(), Some(l)),
                        LyricsState::Instrumental => (Status::Instrumental, String::new(), None),
                        LyricsState::NotFound => (Status::NotFound, String::new(), None),
                        LyricsState::Error(e, _) => (Status::Error, e, None),
                    };
                    let lyr_id = lyr.as_ref().map_or(0, |l| Arc::as_ptr(l) as usize);
                    let new_key = (np.title.clone(), np.artist.clone(), status, lyr_id);
                    if key != new_key {
                        key = new_key;
                        m.status = status;
                        m.message = message;
                        m.title = np.title.clone();
                        m.artist = np.artist.clone();
                        m.lyrics = lyr;
                        m.onsets.clear();
                        m.version += 1;
                    }
                    let pos = sing_along::apply_offset(np.position, offset);
                    let pos_ms = pos.as_secs_f64() * 1000.0;
                    m.clock.update(pos_ms, np.playing);
                    if np.playing && !heard.is_empty() {
                        // When each onset was heard, as a song position.
                        let now = Instant::now();
                        for t in heard {
                            let ago = now.saturating_duration_since(t).as_secs_f64() * 1000.0;
                            m.onsets.push((pos_ms - ago).max(0.0) as u64);
                        }
                        // Keep the last 20 s; older ones no longer matter.
                        let keep_from = (pos_ms - 20_000.0).max(0.0) as u64;
                        m.onsets.retain(|&o| o >= keep_from);
                    }
                }
            }
            drop(m);
            thread::sleep(TICK);
        }
    });
}
