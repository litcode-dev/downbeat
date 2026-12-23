//! Runs the whole pipeline, with the real network, on synthesized songs.

use std::f32::consts::TAU;
use std::sync::Arc;

use downbeat::analysis::{Analysis, analyze, analyze_file};
use downbeat::audio::Audio;
use downbeat::progress::Progress;

const RATE: u32 = 22_050;

struct Song {
    bpm: f32,
    /// One letter per half beat: k(ick), s(nare), h(at), or a rest.
    drums: &'static str,
    /// MIDI notes held for one bar each.
    chords: &'static [[i32; 3]],
    seconds: f32,
}

impl Song {
    fn play(&self) -> Audio {
        let half_beat = 30.0 / self.bpm;
        let steps = self.drums.len();
        let mut noise = 1u32;
        let samples = (0..(self.seconds * RATE as f32) as usize)
            .map(|i| {
                let t = i as f32 / RATE as f32;
                let step = (t / half_beat) as usize;
                let since = t - step as f32 * half_beat;
                noise = noise.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let hiss = noise as f32 / u32::MAX as f32 * 2.0 - 1.0;
                let drum = match self.drums.as_bytes()[step % steps] {
                    b'k' => {
                        (TAU * (50.0 * since - 4.0 * (-since * 30.0).exp())).sin()
                            * (-since * 12.0).exp()
                    }
                    b's' => {
                        (hiss * 0.6 + (TAU * 190.0 * since).sin() * 0.3) * (-since * 18.0).exp()
                    }
                    b'h' => hiss * 0.25 * (-since * 60.0).exp(),
                    _ => 0.0,
                };
                let since_bar = t % (half_beat * steps as f32);
                let chord = self.chords[step / steps % self.chords.len()];
                let tone: f32 = chord
                    .iter()
                    .chain(&[chord[0] - 12])
                    .flat_map(|&note| (1..=4).map(move |h| (note, h as f32)))
                    .map(|(note, h)| {
                        let hz = 440.0 * 2f32.powf((note as f32 - 69.0) / 12.0) * h;
                        (TAU * hz * t).sin() / (h * h)
                    })
                    .sum();
                0.5 * drum + 0.06 * tone * (-since_bar * 0.8).exp()
            })
            .collect();
        Audio {
            samples,
            rate: RATE,
            truncated: false,
        }
    }

    fn analyze(&self) -> Analysis {
        analyze(&self.play(), &Arc::new(Progress::default())).unwrap()
    }
}

const C_MAJOR: &[[i32; 3]] = &[[60, 64, 67], [65, 69, 72], [67, 71, 74], [60, 64, 67]];
const A_MINOR: &[[i32; 3]] = &[[57, 60, 64], [62, 65, 69], [64, 68, 71], [57, 60, 64]];

fn check(song: Song, signature: &str, key: &str) {
    let found = song.analyze();
    let bpm = found.tempo.unwrap().bpm;
    assert!(
        (bpm - song.bpm).abs() < 0.5,
        "{} BPM came out as {bpm}",
        song.bpm
    );
    assert_eq!(found.meter.unwrap().signature.to_string(), signature);
    assert_eq!(found.key.unwrap().key.to_string(), key);

    // The metronome clicks on the beats, with its accents where the bars start.
    let bar = song.drums.len() / 2;
    let beats = song.seconds * song.bpm / 60.0;
    assert!(
        found.clicks.len() as f32 > beats - 4.0,
        "{} clicks",
        found.clicks.len()
    );
    for click in found.clicks.iter() {
        let beat = click.at * song.bpm / 60.0;
        let off = (beat - beat.round()) * 60.0 / song.bpm;
        assert!(off.abs() < 0.02, "{click:?} is {off} s off the beat");
        let first = (beat.round() as usize).is_multiple_of(bar);
        assert_eq!(click.accent, first, "{click:?}");
    }
}

#[test]
fn rock_beat() {
    check(
        Song {
            bpm: 120.0,
            drums: "khshkhsh",
            chords: C_MAJOR,
            seconds: 40.0,
        },
        "4/4",
        "C major",
    );
}

/// At these tempos 7 beats fall exactly on the network's frame grid, which must not look like 7/4.
#[test]
fn frame_grid_does_not_fake_an_odd_metre() {
    for bpm in [105.0, 140.0] {
        let song = Song {
            bpm,
            drums: "khshkhsh",
            chords: &[[57, 60, 64]],
            seconds: 40.0,
        };
        let found = song.analyze();
        assert_eq!(
            found.meter.unwrap().signature.to_string(),
            "4/4",
            "at {bpm} BPM"
        );
    }
}

#[test]
fn waltz() {
    check(
        Song {
            bpm: 100.0,
            drums: "khshsh",
            chords: A_MINOR,
            seconds: 40.0,
        },
        "3/4",
        "A minor",
    );
}

#[test]
fn five_four() {
    check(
        Song {
            bpm: 150.0,
            drums: "khshshkhsh",
            chords: A_MINOR,
            seconds: 60.0,
        },
        "5/4",
        "A minor",
    );
}

#[test]
fn silence_gives_no_answers() {
    let audio = Audio {
        samples: vec![0.0; RATE as usize * 10],
        rate: RATE,
        truncated: false,
    };
    let found = analyze(&audio, &Arc::new(Progress::default())).unwrap();
    assert!(found.tempo.is_none() && found.meter.is_none() && found.key.is_none());
}

#[test]
fn bad_files_are_explained() {
    let progress = Arc::new(Progress::default());
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("notes.mp3");
    std::fs::write(&path, "this is not music").unwrap();
    let error = analyze_file(&path, &progress).unwrap_err().to_string();
    assert_eq!(
        error,
        "That doesn't look like an audio file this app can read."
    );
    let error = analyze_file(&dir.path().join("gone.mp3"), &progress)
        .unwrap_err()
        .to_string();
    assert_eq!(error, "That file couldn't be opened.");
}

#[test]
fn cancelling_stops_the_analysis() {
    let progress = Arc::new(Progress::default());
    progress.cancel();
    let song = Song {
        bpm: 120.0,
        drums: "khsh",
        chords: C_MAJOR,
        seconds: 10.0,
    };
    assert_eq!(
        analyze(&song.play(), &progress).unwrap_err().to_string(),
        "Cancelled."
    );
}
