# Sing-Along

Shows the lyrics of whatever song is playing on your PC, in time with the music,
so you can sing along while you work. Windows only for now.

## Status

A translucent lyrics bar sits near the bottom (or top) of your screen, on top
of every window. Clicks go straight through it. It follows the song playing in
Spotify, YouTube Music in a browser, or any app in the Windows media flyout,
fetches time-synced lyrics from [LRCLIB](https://lrclib.net), and shows the
current line, colouring each word as it is sung, and the next one.

It is a plain native Windows app (Direct2D + DirectWrite, no browser engine),
so it starts instantly and uses little memory.

Everything is set from the **tray icon** (if you don't see it, click the `^`
arrow next to the clock and drag it onto the taskbar), or press
**Ctrl+Alt+L** anywhere to open the same menu: show/hide, position,
size, background, timing nudges, and the experimental audio mode. Choices are
saved in `%APPDATA%\Sing-Along\settings.json`. If something goes wrong,
`%APPDATA%\Sing-Along\log.txt` says what happened at startup.

The terminal version is still there as `cli`.

## Run it

1. Install Rust from <https://rustup.rs> (the default MSVC toolchain is fine).
2. In this folder, run:

   ```
   cargo run --release              # the overlay
   cargo run --release --bin cli    # the terminal version
   ```

3. Play a song in Spotify or YouTube Music.

If the lyrics run ahead of or behind the music, use Timing in the tray menu
(or `--offset <ms>` on the command line; positive shows lines earlier).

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
- `src/sync.rs` works out the line, word and fill for a moment in the song,
  running its own clock between the player's updates so the fill is smooth.
- `src/native/` is the overlay: a layered, click-through Win32 window drawn
  with Direct2D in software (no GPU process), the tray icon and its menu. It
  redraws at about 30 fps only while something moves and skips frames that
  would look the same; when paused or idle it checks four times a second.
- `src/settings.rs` loads and saves the tray choices.
- `src/bin/cli.rs` is the terminal version.

## Tests

```
cargo test --lib                    # offline tests
cargo test --lib -- --ignored       # also queries the real LRCLIB service
```
