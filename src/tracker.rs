//! Follows the playing song and keeps its lyrics loaded.
//! Shared by the overlay app and the terminal prototype.

use std::collections::HashMap;
use std::sync::{Arc, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use crate::lyrics::{self, Fetched, Lyrics, TrackQuery};
use crate::player::{NowPlaying, Player};

/// After a failed lookup, wait this long before trying the same song again.
pub const RETRY_AFTER: Duration = Duration::from_secs(30);

#[derive(Clone)]
pub enum LyricsState {
    Loading,
    Ready(Arc<Lyrics>),
    Instrumental,
    NotFound,
    Error(String, Instant),
}

/// What is playing right now and the lyrics for it.
pub enum Snapshot {
    Nothing,
    PlayerError(String),
    Playing { np: NowPlaying, lyrics: LyricsState },
}

pub struct Tracker {
    player: Player,
    cache: HashMap<TrackQuery, LyricsState>,
    tx: mpsc::Sender<(TrackQuery, LyricsState)>,
    rx: mpsc::Receiver<(TrackQuery, LyricsState)>,
}

impl Tracker {
    pub fn new() -> anyhow::Result<Self> {
        let (tx, rx) = mpsc::channel();
        Ok(Self {
            player: Player::new()?,
            cache: HashMap::new(),
            tx,
            rx,
        })
    }

    /// Reads the player and starts a lyrics lookup in the background when
    /// the song is new (or a previous lookup failed a while ago).
    pub fn poll(&mut self) -> Snapshot {
        while let Ok((q, state)) = self.rx.try_recv() {
            self.cache.insert(q, state);
        }
        let np = match self.player.now_playing() {
            Ok(Some(np)) => np,
            Ok(None) => return Snapshot::Nothing,
            Err(e) => return Snapshot::PlayerError(format!("{e:#}")),
        };
        let q = query_for(&np);
        let stale = match self.cache.get(&q) {
            None => true,
            Some(LyricsState::Error(_, at)) => at.elapsed() >= RETRY_AFTER,
            Some(_) => false,
        };
        if stale {
            self.cache.insert(q.clone(), LyricsState::Loading);
            let (tx, q2) = (self.tx.clone(), q.clone());
            thread::spawn(move || {
                let state = match lyrics::fetch(&q2) {
                    Ok(Fetched::Synced(l)) => LyricsState::Ready(Arc::new(l)),
                    Ok(Fetched::Instrumental) => LyricsState::Instrumental,
                    Ok(Fetched::NotFound) => LyricsState::NotFound,
                    Err(e) => LyricsState::Error(format!("{e:#}"), Instant::now()),
                };
                let _ = tx.send((q2, state));
            });
        }
        let lyrics = self.cache[&q].clone();
        Snapshot::Playing { np, lyrics }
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
