//! Scores the analysis against human labels.
//!
//!     cargo run --release --example evaluate -- <manifest.tsv> [threads]
//!
//! Each manifest line: audio path, BPM, beats per bar, key ("9m" for A minor, semitones above C).
//! Any label may be "-" if unknown. Prints one line per song to stdout and totals to stderr.

use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use downbeat::analysis::analyze_file;
use downbeat::key::Key;
use downbeat::progress::Progress;

#[derive(Default, Debug)]
struct Totals {
    failed: u32,
    tempo: [u32; 3],
    meter: [u32; 2],
    key: (u32, u32, f32),
}

/// The MIREX key score: partial credit for musically close mistakes.
fn mirex(found: Key, label: Key) -> f32 {
    let up = (found.tonic + 12 - label.tonic) % 12;
    if found == label {
        1.0
    } else if found.minor == label.minor && (up == 7 || up == 5) {
        0.5
    } else if found == label.relative() {
        0.3
    } else if up == 0 {
        0.2
    } else {
        0.0
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let manifest = std::fs::read_to_string(&args[0]).expect("manifest");
    let threads: usize = args.get(1).map_or(3, |t| t.parse().expect("threads"));
    let songs: Vec<Vec<&str>> = manifest.lines().map(|l| l.split('\t').collect()).collect();
    let (next, totals) = (AtomicUsize::new(0), Mutex::new(Totals::default()));

    std::thread::scope(|scope| {
        for _ in 0..threads {
            scope.spawn(|| {
                while let Some(song) = songs.get(next.fetch_add(1, Ordering::Relaxed)) {
                    let result = analyze_file(Path::new(song[0]), &Arc::new(Progress::default()));
                    let mut t = totals.lock().unwrap();
                    let Ok(r) = result else {
                        t.failed += 1;
                        println!("{}\tFAILED", song[0]);
                        continue;
                    };
                    if let Ok(label) = song[1].parse::<f32>() {
                        let near = |k: f32| {
                            r.tempo
                                .is_some_and(|x| (x.bpm / (label * k) - 1.0).abs() < 0.04)
                        };
                        t.tempo[0] += 1;
                        t.tempo[1] += near(1.0) as u32;
                        t.tempo[2] += [1.0, 2.0, 3.0, 0.5, 1.0 / 3.0].into_iter().any(near) as u32;
                    }
                    if let Ok(label) = song[2].parse::<usize>() {
                        t.meter[0] += 1;
                        t.meter[1] +=
                            r.meter.as_ref().is_some_and(|m| m.beats_per_bar == label) as u32;
                    }
                    if let Ok(tonic) = song[3].trim_end_matches('m').parse() {
                        let label = Key {
                            tonic,
                            minor: song[3].ends_with('m'),
                        };
                        let score = r.key.map_or(0.0, |k| mirex(k.key, label));
                        t.key.0 += 1;
                        t.key.1 += (score == 1.0) as u32;
                        t.key.2 += score;
                    }
                    println!(
                        "{}\t{:.1}\t{} ({}, {:.2})\t{}\t{:.3}\tlabels {} {} {}",
                        Path::new(song[0]).file_stem().unwrap().to_string_lossy(),
                        r.tempo.map_or(0.0, |t| t.bpm),
                        r.meter
                            .as_ref()
                            .map_or("-".into(), |m| m.signature.to_string()),
                        r.meter.as_ref().map_or(0, |m| m.beats_per_bar),
                        r.meter.as_ref().map_or(0.0, |m| m.agreement),
                        r.key.map_or("-".into(), |k| k.key.to_string()),
                        r.key.map_or(0.0, |k| k.confidence),
                        song[1],
                        song[2],
                        song[3],
                    );
                }
            });
        }
    });

    let t = totals.into_inner().unwrap();
    let percent = |n: f32, of: u32| 100.0 * n / of.max(1) as f32;
    eprintln!("failed to analyse: {}", t.failed);
    eprintln!(
        "tempo   {} songs: {:.1}% exact level, {:.1}% allowing half/double/triple",
        t.tempo[0],
        percent(t.tempo[1] as f32, t.tempo[0]),
        percent(t.tempo[2] as f32, t.tempo[0])
    );
    eprintln!(
        "metre   {} songs: {:.1}%",
        t.meter[0],
        percent(t.meter[1] as f32, t.meter[0])
    );
    eprintln!(
        "key     {} songs: {:.1}% exact, {:.1} MIREX score",
        t.key.0,
        percent(t.key.1 as f32, t.key.0),
        percent(t.key.2, t.key.0)
    );
}
