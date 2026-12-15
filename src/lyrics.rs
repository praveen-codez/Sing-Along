//! Synced lyrics: parsing LRC text and fetching it from LRCLIB.

use std::time::Duration;

use anyhow::{Context, Result};
use serde::Deserialize;

/// One timed lyric line. `text` is empty for instrumental gaps.
#[derive(Debug, Clone, PartialEq)]
pub struct Line {
    pub start: Duration,
    /// When the singing of this line stops (the next line may start later).
    pub end: Duration,
    pub text: String,
    /// Each word with its start time. The text of all words joined together
    /// is the line text. Empty for instrumental gaps.
    pub words: Vec<Word>,
    /// True when word times come from the lyrics source rather than our estimate.
    pub word_synced: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Word {
    pub start: Duration,
    /// Includes its trailing space, e.g. `"Look "`.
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
            let text = rest.trim();
            for start in stamps {
                lines.push((start, text.to_string()));
            }
        }
        lines.sort_by_key(|l| l.0);
        Self::from_line_times(lines)
    }

    /// Builds lyrics from line start times only, estimating when each word
    /// is sung. Also understands "enhanced LRC" word tags like `<00:12.34>`.
    fn from_line_times(raw: Vec<(Duration, String)>) -> Self {
        let mut lines = Vec::with_capacity(raw.len());
        for (i, (start, text)) in raw.iter().enumerate() {
            let next = raw.get(i + 1).map(|l| l.0);
            if let Some((plain, words)) = parse_word_tags(*start, text) {
                let last = words.last().map_or(*start, |w| w.start);
                let end = next.unwrap_or(last + LAST_WORD);
                lines.push(Line {
                    start: *start,
                    end,
                    text: plain,
                    words,
                    word_synced: true,
                });
                continue;
            }
            let (words, end) = estimate_words(*start, next, text);
            lines.push(Line {
                start: *start,
                end,
                text: text.clone(),
                words,
                word_synced: false,
            });
        }
        Self { lines }
    }

    /// Parses LRCLIB's `lyricsfile` YAML, which carries real per-word times.
    /// Returns `None` if it has no word timings, so line timings are used.
    pub fn parse_lyricsfile(yaml: &str) -> Option<Self> {
        #[derive(Deserialize)]
        struct File {
            #[serde(default)]
            lines: Vec<FileLine>,
        }
        #[derive(Deserialize)]
        struct FileLine {
            #[serde(default)]
            text: String,
            start_ms: u64,
            end_ms: Option<u64>,
            #[serde(default)]
            words: Vec<FileWord>,
        }
        #[derive(Deserialize)]
        struct FileWord {
            text: String,
            start_ms: u64,
        }

        let file: File = serde_saphyr::from_str(yaml).ok()?;
        if !file.lines.iter().any(|l| !l.words.is_empty()) {
            return None;
        }
        let ms = Duration::from_millis;
        let mut lines: Vec<Line> = Vec::with_capacity(file.lines.len() * 2);
        for (i, l) in file.lines.iter().enumerate() {
            let start = ms(l.start_ms);
            let next_start = file.lines.get(i + 1).map(|n| ms(n.start_ms));
            let (words, end) = if l.words.is_empty() {
                estimate_words(start, next_start, &l.text)
            } else {
                let words: Vec<Word> = l
                    .words
                    .iter()
                    .map(|w| Word {
                        start: ms(w.start_ms),
                        text: w.text.clone(),
                    })
                    .collect();
                let last = words.last().map_or(start, |w| w.start);
                let end = l.end_ms.map(ms).unwrap_or(last + LAST_WORD).max(last);
                (words, end)
            };
            lines.push(Line {
                start,
                end,
                text: l.text.clone(),
                word_synced: !l.words.is_empty(),
                words,
            });
            // A long silence after this line becomes an empty "gap" line, so
            // the overlay can show a note instead of a finished line.
            if let Some(n) = next_start
                && n > end + GAP_LINE
            {
                lines.push(Line {
                    start: end + LINGER,
                    end: n,
                    text: String::new(),
                    words: vec![],
                    word_synced: false,
                });
            }
        }
        lines.sort_by_key(|l| l.start);
        Some(Self { lines })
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

/// How long the last word of a line lasts when nothing says otherwise.
const LAST_WORD: Duration = Duration::from_millis(600);
/// Silences longer than this between lines get their own empty line.
const GAP_LINE: Duration = Duration::from_millis(3500);
/// How long a finished line stays up before a gap line replaces it.
const LINGER: Duration = Duration::from_millis(1200);
/// Rough time per syllable when estimating how long a line is sung.
const PER_SYLLABLE: Duration = Duration::from_millis(330);

/// Estimates word start times for a line that only has a start time.
///
/// Words get time in proportion to their syllables (a vowel-group count,
/// which tracks sung length far better than letters do), and the line is
/// assumed to be sung at a natural pace rather than stretched over a long
/// instrumental gap that follows it.
fn estimate_words(start: Duration, next: Option<Duration>, text: &str) -> (Vec<Word>, Duration) {
    let pieces = split_words(text);
    if pieces.is_empty() {
        return (vec![], next.unwrap_or(start));
    }
    let weights: Vec<f64> = pieces.iter().map(|w| syllables(w) as f64 + 0.35).collect();
    let total: f64 = weights.iter().sum();
    let natural = PER_SYLLABLE.mul_f64(total) + Duration::from_millis(250);
    // Leave a short breath before the next line.
    let available = next.map(|n| n.saturating_sub(start).mul_f64(0.92));
    let sung = match available {
        Some(a) => a
            .min(natural.mul_f64(1.6))
            .max(Duration::from_millis(300).min(a)),
        None => natural,
    };
    let mut t = 0.0;
    let words = pieces
        .into_iter()
        .zip(&weights)
        .map(|(text, w)| {
            let word = Word {
                start: start + sung.mul_f64(t / total),
                text,
            };
            t += w;
            word
        })
        .collect();
    (words, start + sung)
}

/// Splits a line into words, each keeping its trailing whitespace.
fn split_words(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut cur = String::new();
    for c in text.chars() {
        if c.is_whitespace() {
            cur.push(' ');
        } else {
            if cur.ends_with(' ') {
                out.push(std::mem::take(&mut cur));
            }
            cur.push(c);
        }
    }
    if !cur.trim().is_empty() {
        out.push(cur.trim_end().to_string());
    }
    out
}

/// Counts vowel groups as a cheap syllable estimate ("everything" -> 3).
/// Scripts without Latin vowels (e.g. Hindi, Japanese) count characters.
fn syllables(word: &str) -> usize {
    let lower = word.to_lowercase();
    let letters: Vec<char> = lower.chars().filter(|c| c.is_alphanumeric()).collect();
    if letters.is_empty() {
        return 1;
    }
    if !letters.iter().all(|c| c.is_ascii()) {
        return letters.len().div_ceil(2).max(1);
    }
    // "y" is a vowel at the end of a word ("happy") or when there is no
    // other vowel ("my", "rhythm"), not inside "everything" or "yellow".
    let has_vowel = letters.iter().any(|c| "aeiou".contains(*c));
    let is_vowel = |i: usize, c: char| {
        "aeiou".contains(c) || (c == 'y' && (!has_vowel || (i > 0 && i + 1 == letters.len())))
    };
    let mut groups = 0;
    let mut prev = false;
    for (i, &c) in letters.iter().enumerate() {
        let v = is_vowel(i, c);
        if v && !prev {
            groups += 1;
        }
        prev = v;
    }
    // A silent final "e" ("shine", "came") is not its own syllable.
    if groups > 1 && letters.ends_with(&['e']) && !letters.ends_with(&['l', 'e']) {
        groups -= 1;
    }
    groups.max(1)
}

/// Enhanced LRC: `<00:12.10>Look <00:12.50>at <00:12.70>the <00:13.00>stars`.
fn parse_word_tags(line_start: Duration, text: &str) -> Option<(String, Vec<Word>)> {
    if !text.contains('<') {
        return None;
    }
    let mut words = Vec::new();
    let mut rest = text;
    let mut lead = String::new();
    // Text before the first tag belongs to a word that starts with the line.
    if let Some(i) = rest.find('<') {
        lead = rest[..i].to_string();
        rest = &rest[i..];
    }
    if !lead.trim().is_empty() {
        words.push(Word {
            start: line_start,
            text: lead,
        });
    }
    while let Some(after) = rest.strip_prefix('<') {
        let end = after.find('>')?;
        let start = parse_timestamp(&after[..end])?;
        let tail = &after[end + 1..];
        let next = tail.find('<').unwrap_or(tail.len());
        let text = &tail[..next];
        if !text.trim().is_empty() {
            words.push(Word {
                start,
                text: text.to_string(),
            });
        }
        rest = &tail[next..];
    }
    if words.is_empty() {
        return None;
    }
    let plain: String = words.iter().map(|w| w.text.as_str()).collect();
    Some((plain.trim().to_string(), words))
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
    /// YAML with per-word timings, when LRCLIB has them.
    lyricsfile: Option<String>,
    duration: Option<f64>,
    #[serde(default)]
    instrumental: bool,
}

impl LrclibRecord {
    fn has_word_sync(&self) -> bool {
        self.lyricsfile
            .as_deref()
            .is_some_and(|y| y.contains("words:"))
    }

    /// Word-timed lyrics if available, otherwise line-timed ones.
    fn lyrics(&self) -> Option<Lyrics> {
        if let Some(l) = self
            .lyricsfile
            .as_deref()
            .and_then(Lyrics::parse_lyricsfile)
        {
            return Some(l);
        }
        let l = Lyrics::parse_lrc(self.synced_lyrics.as_deref()?);
        (!l.is_empty()).then_some(l)
    }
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
        if let Some(lyrics) = rec.lyrics() {
            return Ok(Fetched::Synced(lyrics));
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
        .min_by_key(|r| {
            let off = match (q.duration_secs, r.duration) {
                (Some(ours), Some(theirs)) => (ours as f64 - theirs).abs() as u64,
                _ => 0,
            };
            (!r.has_word_sync(), off)
        });
    Ok(match best.and_then(|r| r.lyrics()) {
        Some(l) => Fetched::Synced(l),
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
    fn counts_syllables() {
        let n: Vec<_> = [
            "Look",
            "everything",
            "shine",
            "yellow",
            "beautiful",
            "little",
            "I",
        ]
        .iter()
        .map(|w| syllables(w))
        .collect();
        assert_eq!(n, [1, 3, 1, 2, 3, 2, 1]);
    }

    #[test]
    fn estimates_words_without_stretching_over_gaps() {
        let l = Lyrics::parse_lrc("[00:10.00] Look at the stars\n[00:40.00] Next");
        let line = &l.lines[0];
        assert!(!line.word_synced);
        let texts: Vec<_> = line.words.iter().map(|w| w.text.as_str()).collect();
        assert_eq!(texts, ["Look ", "at ", "the ", "stars"]);
        // Words are in order and the line is sung in a few seconds, not 30.
        assert!(line.words.windows(2).all(|w| w[0].start < w[1].start));
        assert!(line.end < Duration::from_secs(14), "{:?}", line.end);
        // A tight gap is respected.
        let l = Lyrics::parse_lrc("[00:10.00] Look at the stars\n[00:11.00] Next");
        assert!(l.lines[0].end <= Duration::from_secs(11));
    }

    #[test]
    fn parses_enhanced_lrc_word_tags() {
        let l = Lyrics::parse_lrc("[00:12.00]<00:12.00>Look <00:12.50>at <00:13.10>stars");
        let line = &l.lines[0];
        assert!(line.word_synced);
        assert_eq!(line.text, "Look at stars");
        assert_eq!(line.words[1].start, Duration::from_millis(12_500));
    }

    #[test]
    fn parses_lyricsfile_word_times() {
        let yaml = "version: '1.0'\nlines:\n- text: Look at the stars\n  start_ms: 33370\n  end_ms: 34667\n  words:\n  - text: 'Look '\n    start_ms: 33370\n  - text: 'at '\n    start_ms: 33803\n  - text: 'the '\n    start_ms: 33944\n  - text: stars\n    start_ms: 34152\n- text: Look how they shine\n  start_ms: 46160\n  end_ms: 48588\n  words:\n  - text: 'Look '\n    start_ms: 46160\n  - text: 'how they shine'\n    start_ms: 46351\n";
        let l = Lyrics::parse_lyricsfile(yaml).unwrap();
        // The long silence between the lines becomes an empty gap line.
        let texts: Vec<_> = l.lines.iter().map(|x| x.text.as_str()).collect();
        assert_eq!(texts, ["Look at the stars", "", "Look how they shine"]);
        assert!(l.lines[0].word_synced);
        assert_eq!(l.lines[0].words[3].start, Duration::from_millis(34_152));
        assert_eq!(l.lines[0].end, Duration::from_millis(34_667));
        // No word timings at all: fall back to the LRC text.
        assert!(Lyrics::parse_lyricsfile("lines:\n- text: hi\n  start_ms: 1\n").is_none());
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
            Fetched::Synced(l) => {
                let line = l
                    .lines
                    .iter()
                    .find(|x| x.text == "Look at the stars")
                    .unwrap();
                assert!(line.word_synced, "expected real word timings");
            }
            _ => panic!("expected synced lyrics"),
        }
    }
}
