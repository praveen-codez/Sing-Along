# Sing-Along

Shows the lyrics of whatever song is playing on your PC, in time with the music,
so you can sing along while you work. Windows only for now.

## Status

**Step 2 (this version): overlay.** A translucent lyrics bar sits near the
bottom of your screen, on top of every window. Clicks go straight through it.
It follows the song playing in Spotify, YouTube Music in a browser, or any app
in the Windows media flyout, fetches time-synced lyrics from
[LRCLIB](https://lrclib.net), and shows the current line (each word filling with
colour as it is sung) and the next one. A tray icon lets you hide it or quit.

The step 1 terminal version is still there as `cli`.

Coming next: Instagram-style animated transitions paced by the lyric timings,
word by word where available (step 3), then settings and an installer (step 4).

## Run it

1. Install Rust from <https://rustup.rs> (the default MSVC toolchain is fine).
   Windows 10 and 11 already have the WebView2 runtime the overlay uses.
2. In this folder, run:

   ```
   cargo run --release              # the overlay
   cargo run --release --bin cli    # the terminal version
   ```

3. Play a song in Spotify or YouTube Music. Right-click the tray icon to hide
   the lyrics or quit.

If the lyrics run ahead of or behind the music, shift them with `--offset`
(milliseconds; positive shows lines earlier):

```
cargo run --release -- --offset 300
```

## How it works

- `src/player.rs` reads the title, artist, length and playback position from
  the Windows media session API. Apps only report the position when it
  changes, so the time since that report is added on.
- `src/lyrics.rs` looks the song up on LRCLIB (exact match, then a search that
  prefers word-timed versions and the closest length) and cleans titles like
  "(Official Video)". When LRCLIB has per-word timings (its `lyricsfile`) each
  word lights up exactly when it is sung. Otherwise the whole line lights up
  when it starts, because guessed word timings drift from the singing.
- **Experimental:** tick "Listen to the music for word timing" in the tray menu
  and, for songs without word timings, Sing-Along listens to what your PC is
  playing (loopback, not the microphone). `src/onset.rs` finds moments where
  the centre of the mix, where vocals sit, suddenly gets louder in the voice
  range, and the overlay snaps each word to the nearest one. It costs a few
  multiplications per audio sample.
- `src/tracker.rs` ties the two together and caches lyrics per song.
- `src/main.rs` is the Tauri overlay: a transparent, always-on-top window that
  ignores the mouse. It sends the lyrics to the page once per song and the
  playback position ten times a second.
- `ui/` is the page drawn in the overlay. It runs its own clock between
  updates so the colour fill moves smoothly.
- `src/bin/cli.rs` is the terminal version.

## Tests

```
cargo test --lib                    # offline tests
cargo test --lib -- --ignored       # also queries the real LRCLIB service
```
