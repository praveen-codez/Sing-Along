# Sing-Along

Shows the lyrics of whatever song is playing on your PC, in time with the music,
so you can sing along while you work. Windows only for now.

## Status

**Step 1 (this version): terminal prototype.** It follows the song playing in
Spotify, YouTube Music in a browser, or any app that shows up in the Windows
media flyout, fetches time-synced lyrics from [LRCLIB](https://lrclib.net), and
prints the previous, current and next line as the song plays.

Coming next: a translucent, click-through overlay window (step 2), animated
line transitions paced by the lyric timings (step 3), then settings and an
installer (step 4).

## Run it

1. Install Rust from <https://rustup.rs> (the default MSVC toolchain is fine).
2. In this folder, run:

   ```
   cargo run --release
   ```

3. Play a song in Spotify or YouTube Music. Use Windows Terminal for colours.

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
  prefers the closest length), cleans titles like "(Official Video)", and parses
  the LRC timestamps.
- `src/main.rs` polls every 50 ms and redraws when the line changes.

## Tests

```
cargo test                    # offline tests
cargo test -- --ignored       # also queries the real LRCLIB service
```
