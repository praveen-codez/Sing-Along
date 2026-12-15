//! Synced lyrics: parsing LRC text and fetching it from LRCLIB.

use std::time::Duration;

use anyhow::{Context, Result};
use serde::Deserialize;

/// One timed lyric line. `text` is empty for instrumental gaps.
#[derive(Debug, Clone, PartialEq)]
pub struct Line {
    pub start: Duration,
    pub text: String,
}

/// Lyrics for one track, sorted by start time.
#[derive(Debug, Clone, Default)]
pub struct Lyrics {
    pub lines: Vec<Line>,
}

impl Lyrics {
    /// Parses LRC text such as `[01:02.34] some words`.
    /// Lines with several timestamps (`[00:10.00][00:50.00] chorus`) are expanded.
    /// Metadata tags like `[ar:Artist]` and malformed lines are skipped.
    pub fn parse_lrc(text: &str) -> Self {
        let mut lines = Vec::new();
        for raw in text.lines() {
            let mut rest = raw.trim();
            let mut stamps = Vec::new();
            while let Some(after) = rest.strip_prefix('[') {
                let Some(end) = after.find(']') else { break };
                match parse_timestamp(&after[..end]) {
                    Some(t) => stamps.push(t),
                    None => break,
                }
                rest = &after[end + 1..];
            }
            let text = rest.trim().to_string();
            for start in stamps {
                lines.push(Line {
                    start,
                    text: text.clone(),
                });
            }
        }
        lines.sort_by_key(|l| l.start);
        Self { lines }
    }

    /// Index of the line being sung at `pos`, or `None` before the first line.
    pub fn index_at(&self, pos: Duration) -> Option<usize> {
        // Number of lines that have started; the last of those is current.
        let started = self.lines.partition_point(|l| l.start <= pos);
        started.checked_sub(1)
    }

    pub fn is_empty(&self) -> bool {
        self.lines.is_empty()
    }
}

/// Parses `mm:ss`, `mm:ss.xx` or `mm:ss.xxx`.
fn parse_timestamp(s: &str) -> Option<Duration> {
    let (min, sec) = s.split_once(':')?;
    let min: u64 = min.trim().parse().ok()?;
    let sec: f64 = sec.trim().parse().ok()?;
    if !(0.0..60.0).contains(&sec) {
        return None;
    }
    Some(Duration::from_secs(min * 60) + Duration::from_secs_f64(sec))
}

/// What we know about the playing track, used to look up lyrics.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct TrackQuery {
    pub title: String,
    pub artist: String,
    pub album: String,
    pub duration_secs: Option<u64>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct LrclibRecord {
    synced_lyrics: Option<String>,
    duration: Option<f64>,
    #[serde(default)]
    instrumental: bool,
}

pub enum Fetched {
    Synced(Lyrics),
    Instrumental,
    NotFound,
}

const API: &str = "https://lrclib.net/api";
const USER_AGENT: &str = concat!(
    "sing-along/",
    env!("CARGO_PKG_VERSION"),
    " (https://github.com/praveen-codez/Sing-Along)"
);

/// Looks up synced lyrics on LRCLIB: an exact match first, then a search.
pub fn fetch(q: &TrackQuery) -> Result<Fetched> {
    let title = clean_title(&q.title);
    let artist = clean_artist(&q.artist);

    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(10)))
        .http_status_as_error(false)
        // Use the OS TLS stack and the OS certificate store (SChannel on
        // Windows), so antivirus or company proxies that the PC trusts work too.
        .tls_config(
            ureq::tls::TlsConfig::builder()
                .provider(ureq::tls::TlsProvider::NativeTls)
                .root_certs(ureq::tls::RootCerts::PlatformVerifier)
                .build(),
        )
        .build()
        .into();

    // 1. Exact match on title + artist (+ album/duration when known).
    let mut req = agent
        .get(format!("{API}/get"))
        .header("User-Agent", USER_AGENT)
        .query("track_name", &title)
        .query("artist_name", &artist);
    if !q.album.is_empty() {
        req = req.query("album_name", &q.album);
    }
    if let Some(d) = q.duration_secs {
        req = req.query("duration", d.to_string());
    }
    let mut resp = req.call().context("contacting LRCLIB")?;
    if resp.status() == 200 {
        let rec: LrclibRecord = resp.body_mut().read_json()?;
        if rec.instrumental {
            return Ok(Fetched::Instrumental);
        }
        if let Some(text) = rec.synced_lyrics {
            let lyrics = Lyrics::parse_lrc(&text);
            if !lyrics.is_empty() {
                return Ok(Fetched::Synced(lyrics));
            }
        }
    }

    // 2. Fuzzy search; prefer synced results whose length is closest to ours.
    let mut resp = agent
        .get(format!("{API}/search"))
        .header("User-Agent", USER_AGENT)
        .query("track_name", &title)
        .query("artist_name", &artist)
        .call()
        .context("searching LRCLIB")?;
    if resp.status() != 200 {
        return Ok(Fetched::NotFound);
    }
    let results: Vec<LrclibRecord> = resp.body_mut().read_json()?;
    let best = results
        .into_iter()
        .filter(|r| {
            r.synced_lyrics
                .as_deref()
                .is_some_and(|s| !s.trim().is_empty())
        })
        .filter(|r| match (q.duration_secs, r.duration) {
            // Reject versions that are clearly different recordings.
            (Some(ours), Some(theirs)) => (ours as f64 - theirs).abs() <= 10.0,
            _ => true,
        })
        .min_by_key(|r| match (q.duration_secs, r.duration) {
            (Some(ours), Some(theirs)) => (ours as f64 - theirs).abs() as u64,
            _ => 0,
        });
    Ok(match best.and_then(|r| r.synced_lyrics) {
        Some(text) => Fetched::Synced(Lyrics::parse_lrc(&text)),
        None => Fetched::NotFound,
    })
}

/// Removes the noise video sites add to titles, e.g. "(Official Video)".
pub fn clean_title(title: &str) -> String {
    const NOISE: &[&str] = &[
        "official music video",
        "official video",
        "official audio",
        "official lyric video",
        "lyric video",
        "lyrics",
        "audio",
        "visualizer",
        "hd",
        "4k",
        "remastered",
    ];
    let mut out = String::with_capacity(title.len());
    let mut depth = 0usize;
    let mut bracket = String::new();
    for c in title.chars() {
        match c {
            '(' | '[' => {
                if depth == 0 {
                    bracket.clear();
                }
                depth += 1;
                bracket.push(c);
            }
            ')' | ']' if depth > 0 => {
                bracket.push(c);
                depth -= 1;
                if depth == 0 {
                    let inner = bracket[1..bracket.len() - 1].trim().to_lowercase();
                    let noisy = NOISE
                        .iter()
                        .any(|n| inner == *n || inner.starts_with(&format!("{n} ")))
                        || inner.starts_with("official")
                        || inner.contains("remaster");
                    if !noisy {
                        out.push_str(&bracket);
                    }
                }
            }
            _ if depth > 0 => bracket.push(c),
            _ => out.push(c),
        }
    }
    if depth > 0 {
        out.push_str(&bracket);
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// YouTube auto-generated channels are named "Artist - Topic".
pub fn clean_artist(artist: &str) -> String {
    let a = artist.trim();
    a.strip_suffix(" - Topic").unwrap_or(a).trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_lrc_and_finds_lines() {
        let l = Lyrics::parse_lrc(
            "[ar:Someone]\n[00:35.66] Look at the stars\n[00:38.46] Look how they shine\n[00:40.36] \n[01:02.5][00:44.170] Repeat",
        );
        let texts: Vec<_> = l.lines.iter().map(|x| x.text.as_str()).collect();
        assert_eq!(
            texts,
            [
                "Look at the stars",
                "Look how they shine",
                "",
                "Repeat",
                "Repeat"
            ]
        );
        assert_eq!(l.index_at(Duration::from_secs(10)), None);
        assert_eq!(l.index_at(Duration::from_millis(35_660)), Some(0));
        assert_eq!(l.index_at(Duration::from_secs(39)), Some(1));
        assert_eq!(l.index_at(Duration::from_secs(500)), Some(4));
    }

    #[test]
    fn cleans_titles() {
        assert_eq!(clean_title("Yellow (Official Video)"), "Yellow");
        assert_eq!(
            clean_title("Song [Official Music Video] (feat. X)"),
            "Song (feat. X)"
        );
        assert_eq!(clean_title("Hey Jude (Remastered 2015)"), "Hey Jude");
        assert_eq!(clean_artist("Coldplay - Topic"), "Coldplay");
    }
}

#[cfg(test)]
mod online {
    use super::*;

    /// Hits the real LRCLIB service: `cargo test -- --ignored`.
    #[test]
    #[ignore]
    fn fetches_real_lyrics() {
        let q = TrackQuery {
            title: "Yellow (Official Video)".into(),
            artist: "Coldplay - Topic".into(),
            album: String::new(),
            duration_secs: Some(267),
        };
        match fetch(&q).unwrap() {
            Fetched::Synced(l) => assert!(l.lines.iter().any(|x| x.text == "Look at the stars")),
            _ => panic!("expected synced lyrics"),
        }
    }
}
