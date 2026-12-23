//! Drives the real window, without a screen.
//!
//! Set `DOWNBEAT_SHOTS=<folder>` to save pictures of it, and `DOWNBEAT_SONG=<file>` to use your own
//! song for the results picture.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use downbeat::app::{App, Source};
use eframe::egui::DroppedFile;
use eframe::egui::accesskit::Role;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;

fn window(source: Option<Source>) -> Harness<'static, App> {
    Harness::builder()
        .with_size([800.0, 680.0])
        .with_pixels_per_point(2.0)
        .build_eframe(|cc| App::new(&cc.egui_ctx, source))
}

#[derive(Debug)]
struct Dropped(PathBuf);

impl DroppedFile for Dropped {
    fn path(&self) -> &Path {
        &self.0
    }

    fn bytes(&self) -> Result<Vec<u8>, String> {
        std::fs::read(&self.0).map_err(|e| e.to_string())
    }
}

fn wait_for(window: &mut Harness<'static, App>, label: &str) {
    let start = Instant::now();
    while window.query_by_label(label).is_none() {
        assert!(
            start.elapsed() < Duration::from_secs(90),
            "never showed {label:?}"
        );
        std::thread::sleep(Duration::from_millis(20));
        window.step();
    }
    window.step();
}

fn save_picture(window: &mut Harness<'static, App>, name: &str) {
    if let Some(folder) = std::env::var_os("DOWNBEAT_SHOTS") {
        window
            .render()
            .unwrap()
            .save(PathBuf::from(folder).join(name))
            .unwrap();
    }
}

/// A 20-second click with an A minor chord, as a WAV file.
fn write_song(path: &std::path::Path) {
    let rate = 22_050u32;
    let samples: Vec<i16> = (0..rate * 20)
        .map(|i| {
            let t = i as f32 / rate as f32;
            let since = t % 0.5;
            let low = if ((t / 0.5) as u32).is_multiple_of(4) {
                55.0
            } else {
                220.0
            };
            let click = (std::f32::consts::TAU * low * since).sin() * (-since * 25.0).exp();
            let chord: f32 = [220.0, 261.63, 329.63]
                .iter()
                .map(|hz| (std::f32::consts::TAU * hz * t).sin())
                .sum();
            ((click * 0.6 + chord * 0.08) * 32_000.0) as i16
        })
        .collect();
    let size = samples.len() as u32 * 2;
    let mut wav = Vec::new();
    wav.extend(b"RIFF");
    wav.extend((36 + size).to_le_bytes());
    wav.extend(b"WAVEfmt \x10\0\0\0\x01\0\x01\0");
    wav.extend(rate.to_le_bytes());
    wav.extend((rate * 2).to_le_bytes());
    wav.extend(b"\x02\0\x10\0data");
    wav.extend(size.to_le_bytes());
    wav.extend(samples.iter().flat_map(|s| s.to_le_bytes()));
    std::fs::write(path, wav).unwrap();
}

#[test]
fn starts_ready_for_a_song() {
    let mut window = window(None);
    window.step();
    window.get_by_label("Drop a song or paste a link");
    save_picture(&mut window, "start.png");
}

#[test]
fn explains_a_link_that_is_not_youtube() {
    let mut window = window(None);
    window.step();
    let field = window.get_by_role(Role::TextInput);
    field.focus();
    window.step();
    window
        .get_by_role(Role::TextInput)
        .type_text("https://example.com/song");
    window.step();
    window.get_by_label("Analyze").click();
    window.step();
    window.step();
    window.get_by_label("That isn't a link to a YouTube video.");
    save_picture(&mut window, "bad-link.png");
}

#[test]
fn shows_the_three_answers_for_a_file() {
    let dir = tempfile::tempdir().unwrap();
    let own = std::env::var_os("DOWNBEAT_SONG").map(PathBuf::from);
    let path = own.clone().unwrap_or_else(|| {
        let path = dir.path().join("My song.wav");
        write_song(&path);
        path
    });
    let mut window = window(Some(Source::File(path)));
    window.step();
    window.get_by_label("Cancel");
    save_picture(&mut window, "working.png");
    wait_for(&mut window, "Time signature");
    save_picture(&mut window, "results.png");
    if own.is_none() {
        window.get_by_label("My song");
        window.get_by_label("120 BPM");
        window.get_by_label("4/4");
        window.get_by_label("A minor");
    }
}

#[test]
fn explains_a_file_it_cannot_read() {
    let mut window = window(Some(Source::File("/no/such/song.mp3".into())));
    wait_for(&mut window, "That didn't work");
    window.get_by_label("That file couldn't be opened.");
    save_picture(&mut window, "failed.png");
}

#[test]
fn a_dropped_song_replaces_the_one_before() {
    let dir = tempfile::tempdir().unwrap();
    let mut window = window(Some(Source::File("/no/such/song.mp3".into())));
    wait_for(&mut window, "That didn't work");
    let path = dir.path().join("Two.wav");
    write_song(&path);
    window
        .input_mut()
        .dropped_files
        .push(Arc::new(Dropped(path)));
    wait_for(&mut window, "Time signature");
    window.get_by_label("Two");
    assert!(window.query_by_label("That didn't work").is_none());
}

#[test]
fn cancelling_goes_back_to_the_start() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("song.wav");
    write_song(&path);
    let mut window = window(Some(Source::File(path)));
    window.step();
    window.get_by_label("Cancel").click();
    window.step();
    window.step();
    window.get_by_label("Drop a song or paste a link");
}
