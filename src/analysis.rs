//! The whole pipeline: a file in, a tempo, time signature and key out.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::Result;

use crate::audio::{self, Audio};
use crate::clicks::{self, Click};
use crate::key::{self, KeyResult};
use crate::progress::Progress;
use crate::rhythm::{self, Meter, Tempo};
use crate::tracker;
use crate::youtube::{self, Download};

/// Points in [`Analysis::waveform`].
const WAVEFORM_POINTS: usize = 1200;

#[derive(Clone, Debug)]
pub struct Analysis {
    pub tempo: Option<Tempo>,
    pub meter: Option<Meter>,
    pub key: Option<KeyResult>,
    pub seconds: f32,
    /// Only the first [`audio::MAX_SECONDS`] were analysed.
    pub truncated: bool,
    /// Loudness from start to end, 0 to 1.
    pub waveform: Vec<f32>,
    /// When a metronome should click to go along with the song.
    pub clicks: Arc<[Click]>,
}

/// Where a song comes from.
#[derive(Clone, Debug, PartialEq)]
pub enum Source {
    File(PathBuf),
    /// A link accepted by [`youtube::parse_url`].
    YouTube(String),
}

/// An analysed song.
pub struct Song {
    pub title: String,
    pub analysis: Analysis,
    /// The audio, if it was downloaded. It's deleted with this.
    pub download: Option<Download>,
}

/// Fetches the song if need be and analyses it.
pub fn analyze_source(source: &Source, progress: &Arc<Progress>) -> Result<Song> {
    match source {
        Source::File(path) => {
            let title = path
                .file_stem()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned();
            Ok(Song {
                title,
                analysis: analyze_file(path, progress)?,
                download: None,
            })
        }
        Source::YouTube(url) => {
            let download = youtube::download(url, progress)?;
            Ok(Song {
                title: download.title.clone(),
                analysis: analyze_file(&download.path, progress)?,
                download: Some(download),
            })
        }
    }
}

pub fn analyze_file(path: &Path, progress: &Arc<Progress>) -> Result<Analysis> {
    progress.stage("Reading the audio");
    let audio = audio::decode(path, progress)?;
    analyze(&audio, progress)
}

pub fn analyze(audio: &Audio, progress: &Arc<Progress>) -> Result<Analysis> {
    progress.stage("Listening for the beat");
    let tracked = tracker::track(audio, progress)?;
    let (tempo, meter) = rhythm::read(
        &tracked.beats,
        &tracked.downbeats,
        tracker::spectrogram(&tracked),
    );
    let clicks = tempo.map_or_else(Vec::new, |tempo| {
        let beats_per_bar = meter.as_ref().map(|m| m.beats_per_bar);
        clicks::along(&tracked.beats, &tracked.downbeats, tempo.bpm, beats_per_bar)
    });

    progress.check()?;
    progress.stage("Working out the key");
    let key = key::detect(audio);

    Ok(Analysis {
        tempo,
        meter,
        key,
        seconds: audio.seconds(),
        truncated: audio.truncated,
        waveform: audio.envelope(WAVEFORM_POINTS),
        clicks: clicks.into(),
    })
}
