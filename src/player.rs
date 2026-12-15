//! Reads what is playing from the OS media controls.
//!
//! On Windows this is the Global System Media Transport Controls (the same
//! source as the volume flyout), which Spotify, browsers playing YouTube
//! Music, and most other players feed.

use std::time::Duration;

#[derive(Debug, Clone)]
pub struct NowPlaying {
    pub app: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub duration: Option<Duration>,
    /// Best estimate of the playback position right now.
    pub position: Duration,
    pub playing: bool,
}

#[cfg(windows)]
pub use windows_impl::Player;

#[cfg(not(windows))]
pub use fallback::Player;

#[cfg(windows)]
mod windows_impl {
    use super::NowPlaying;
    use anyhow::Result;
    use std::time::Duration;
    use windows::Media::Control::{
        GlobalSystemMediaTransportControlsSession as Session,
        GlobalSystemMediaTransportControlsSessionManager as Manager,
        GlobalSystemMediaTransportControlsSessionPlaybackStatus as Status,
    };

    pub struct Player {
        manager: Manager,
    }

    impl Player {
        pub fn new() -> Result<Self> {
            let manager = Manager::RequestAsync()?.join()?;
            Ok(Self { manager })
        }

        /// The session to follow: a playing one if any, preferring the
        /// session Windows itself considers current.
        fn pick_session(&self) -> Result<Option<Session>> {
            let current = self.manager.GetCurrentSession().ok();
            if current.as_ref().is_some_and(is_playing) {
                return Ok(current);
            }
            let sessions = self.manager.GetSessions()?;
            for s in &sessions {
                if is_playing(&s) {
                    return Ok(Some(s));
                }
            }
            Ok(current)
        }

        pub fn now_playing(&self) -> Result<Option<NowPlaying>> {
            let Some(session) = self.pick_session()? else {
                return Ok(None);
            };
            let props = session.TryGetMediaPropertiesAsync()?.join()?;
            let title = props.Title()?.to_string_lossy();
            if title.is_empty() {
                return Ok(None);
            }
            let timeline = session.GetTimelineProperties()?;
            let playing = is_playing(&session);

            let start = ticks(timeline.StartTime()?.duration);
            let end = ticks(timeline.EndTime()?.duration);
            let mut position = ticks(timeline.Position()?.duration).saturating_sub(start);

            // Apps only report the position when it changes (seek, pause,
            // track change), so add the time since that report.
            if playing {
                let updated = timeline.LastUpdatedTime()?.universal_time;
                let now = windows_time::DateTime::now().universal_time;
                if updated > 0 && now > updated {
                    position += Duration::from_nanos(((now - updated) as u64) * 100);
                }
            }
            let duration = end.checked_sub(start).filter(|d| !d.is_zero());
            if let Some(d) = duration {
                position = position.min(d);
            }

            Ok(Some(NowPlaying {
                app: session.SourceAppUserModelId()?.to_string_lossy(),
                title,
                artist: props.Artist()?.to_string_lossy(),
                album: props.AlbumTitle()?.to_string_lossy(),
                duration,
                position,
                playing,
            }))
        }
    }

    fn is_playing(s: &Session) -> bool {
        s.GetPlaybackInfo()
            .and_then(|i| i.PlaybackStatus())
            .is_ok_and(|st| st == Status::Playing)
    }

    fn ticks(t: i64) -> Duration {
        Duration::from_nanos(t.max(0) as u64 * 100)
    }
}

/// Lets the project build and its tests run on non-Windows machines.
#[cfg(not(windows))]
mod fallback {
    use super::NowPlaying;
    use anyhow::{Result, bail};

    pub struct Player;

    impl Player {
        pub fn new() -> Result<Self> {
            bail!("reading the playing song is only supported on Windows for now")
        }

        pub fn now_playing(&self) -> Result<Option<NowPlaying>> {
            Ok(None)
        }
    }
}
