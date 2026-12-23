# Downbeat

Drop in a song or paste a YouTube link, and get its tempo, time signature and key.

It's a native app written in Rust. Songs are analysed on your computer and never uploaded anywhere.

## Build and run

You need [Rust](https://rustup.rs) 1.95 or later.

```sh
./scripts/build-app.sh        # Mac: makes dist/Downbeat.app
```

Or without the bundle:

```sh
./scripts/fetch-models.sh     # once: downloads the 83 MB beat model
cargo run --release
```

It also works in a terminal:

```sh
downbeat song.mp3
downbeat "https://www.youtube.com/watch?v=vmDDOFXSgAs"
```

The app holds one song at a time. A song from YouTube has a **Save audio** button, which keeps the sound
exactly as YouTube sent it, usually as M4A. Without it, the download is deleted when you add another song or
quit.

Press play to hear the song, or click its waveform to play from there. The metronome follows the beats that
were found in the song, with a higher click where each bar starts. While the song is stopped it ticks on its
own, at the song's tempo.

Reads MP3, M4A, AAC, WAV, FLAC, OGG, Opus, AIFF and CAF, and the sound from MP4, MOV, WebM and MKV.
Only the first 20 minutes of a file are analysed.

## How it works

| File | What it does |
|---|---|
| `src/youtube.rs` | Downloads a video's audio with [yt-dlp](https://github.com/yt-dlp/yt-dlp) |
| `src/audio.rs` | Decodes a file to mono samples |
| `src/tracker.rs` | Finds beats and downbeats with the [Beat This!](https://github.com/CPJKU/beat_this) neural network, built into the app |
| `src/rhythm.rs` | Turns those into a tempo and a time signature |
| `src/key.rs` | Finds the key with [stratum-dsp](https://github.com/HLLMR-VENTURES/stratum-dsp) |
| `src/clicks.rs` | Turns the beats into clicks for the metronome |
| `src/player.rs` | Plays the song and the metronome |
| `src/app.rs` | The window |
| `src/look.rs` | Its dark theme, icons and buttons, in the style of the Codex app |

**Odd metres.** The network learnt mostly from 4/4 and 3/4, so its downbeats are unreliable in 5 and 7.
`rhythm.rs` also checks whether the music repeats itself every 5 or 7 beats, which is how it gets
*Take Five* and *Money* right. The metronome's higher click is less certain there: it's steady, but may fall on
another beat than the first.

**Logo.** A play button that points down: play, down, *Downbeat*. `design/logo/draw.py` draws it, and
`assets/icon.icns` and `assets/icon.png` are made from the SVG icon beside it.

**YouTube.** The app uses the yt-dlp on your computer if there is one. If there isn't, or it's too old to
work, the app downloads the official one, checks it against its published checksum and keeps it in its own
data folder. YouTube also needs [Deno](https://deno.com) or Node.js to be installed for some videos. Only
download what you have the right to.

## Tests

```sh
cargo test
cargo test -- --ignored    # also checks the real sound output, silently
```

To score it against your own labelled songs, see `examples/evaluate.rs`.

## How accurate is it?

Measured on 30-second clips from the GTZAN collection, which the beat network never trained on, against
human labels. Whole songs give it more to go on.

| | Right |
|---|---|
| Tempo, 100 songs in 10 genres | 82%, or 94% if half or double time counts |
| Time signature, 92 songs in 4/4 | 97% |
| Time signature, 50 songs in 3/4 | 70% |
| Key, 87 songs | 61% |

Jazz and classical are the hardest. The app says "Not certain" when the evidence is weak. Most wrong keys
are close relatives of the right one, such as C major for C minor. The time signature rules were adjusted
using these same clips, so expect a little less on new music.

## Licences

The Beat This! code and weights are MIT. The [Bravura](https://github.com/steinbergmedia/bravura) and
[Hanken Grotesk](https://github.com/marcologous/hanken-grotesk) fonts are under the SIL Open Font License,
included in `assets/fonts`. On a Mac the app uses the system's own font instead of Hanken Grotesk.
