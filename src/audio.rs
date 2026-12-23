//! Decodes any supported audio (or the audio track of a video) to mono samples.

use std::fs::File;
use std::path::Path;
use std::sync::OnceLock;

use anyhow::{Context, Result, bail};
use symphonia::core::codecs::audio::AudioDecoderOptions;
use symphonia::core::codecs::registry::CodecRegistry;
use symphonia::core::common::Tier;
use symphonia::core::errors::Error;
use symphonia::core::formats::probe::Hint;
use symphonia::core::formats::{FormatOptions, TrackType};
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;

use crate::progress::Progress;

/// Only this much of a file is analysed, to bound memory on hour-long mixes.
pub const MAX_SECONDS: usize = 20 * 60;

/// Extensions offered in the file picker.
pub const EXTENSIONS: &[&str] = &[
    "mp3", "m4a", "aac", "wav", "flac", "ogg", "opus", "aiff", "aif", "caf", "mp4", "mov", "webm",
    "mkv",
];

pub struct Audio {
    pub samples: Vec<f32>,
    pub rate: u32,
    /// True if the file was longer than [`MAX_SECONDS`].
    pub truncated: bool,
}

impl Audio {
    pub fn seconds(&self) -> f32 {
        self.samples.len() as f32 / self.rate as f32
    }

    /// Peak level in each of `n` equal slices, scaled so the loudest is 1.
    pub fn envelope(&self, n: usize) -> Vec<f32> {
        let len = self.samples.len();
        let mut peaks: Vec<f32> = (0..n)
            .map(|i| {
                self.samples[i * len / n..(i + 1) * len / n]
                    .iter()
                    .fold(0.0, |m, s| s.abs().max(m))
            })
            .collect();
        let max = peaks.iter().copied().fold(0.0, f32::max);
        if max > 0.0 {
            peaks.iter_mut().for_each(|p| *p /= max);
        }
        peaks
    }
}

fn codecs() -> &'static CodecRegistry {
    static REGISTRY: OnceLock<CodecRegistry> = OnceLock::new();
    REGISTRY.get_or_init(|| {
        let mut registry = CodecRegistry::new();
        symphonia::default::register_enabled_codecs(&mut registry);
        registry.register_audio_decoder_at_tier::<symphonia_opus::OpusDecoder>(Tier::Fallback);
        registry
    })
}

/// Reads a file to mono samples, for analysis.
pub fn decode(path: &Path, progress: &Progress) -> Result<Audio> {
    let mut audio = Audio {
        samples: Vec::new(),
        rate: 0,
        truncated: false,
    };
    read(path, |frames, channels, rate| {
        progress.check()?;
        audio.rate = rate;
        audio.samples.extend(
            frames
                .chunks_exact(channels)
                .map(|c| c.iter().sum::<f32>() / channels as f32),
        );
        let longest = MAX_SECONDS * rate as usize;
        audio.truncated = audio.samples.len() > longest;
        audio.samples.truncate(longest);
        Ok(!audio.truncated)
    })?;
    if audio.samples.is_empty() {
        bail!("There's no audio in that file.");
    }
    Ok(audio)
}

/// Decodes a file bit by bit. `sink` gets interleaved samples, the number of channels and the sample
/// rate, which stays the same throughout. It returns false when it has had enough.
pub fn read(path: &Path, mut sink: impl FnMut(&[f32], usize, u32) -> Result<bool>) -> Result<()> {
    let file = File::open(path).context("That file couldn't be opened.")?;
    let stream = MediaSourceStream::new(Box::new(file), Default::default());
    let mut hint = Hint::new();
    if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
        hint.with_extension(ext);
    }

    let mut format = symphonia::default::get_probe()
        .probe(
            &hint,
            stream,
            FormatOptions::default(),
            MetadataOptions::default(),
        )
        .context("That doesn't look like an audio file this app can read.")?;
    let track = format
        .default_track(TrackType::Audio)
        .context("There's no audio in that file.")?;
    let track_id = track.id;
    let params = track
        .codec_params
        .as_ref()
        .and_then(|p| p.audio())
        .context("There's no audio in that file.")?;
    let mut decoder = codecs()
        .make_audio_decoder(params, &AudioDecoderOptions::default())
        .context("That file uses an audio format this app can't decode.")?;

    let mut samples = Vec::new();
    let mut rate = 0;
    loop {
        let packet = match format.next_packet() {
            Ok(Some(packet)) => packet,
            Ok(None) => break,
            // A file cut short is still worth analysing up to the cut.
            Err(Error::IoError(_)) if rate != 0 => break,
            Err(e) => return Err(e).context("That file is damaged and couldn't be read."),
        };
        if packet.track_id != track_id {
            continue;
        }
        let decoded = match decoder.decode(&packet) {
            Ok(decoded) => decoded,
            Err(Error::DecodeError(_)) => continue,
            Err(e) => return Err(e).context("That file is damaged and couldn't be read."),
        };
        let channels = decoded.spec().channels().count().max(1);
        if rate == 0 {
            rate = decoded.spec().rate();
        } else if rate != decoded.spec().rate() {
            bail!("That file changes sample rate partway through, which isn't supported.");
        }
        decoded.copy_to_vec_interleaved(&mut samples);
        if !sink(&samples, channels, rate)? {
            break;
        }
    }
    Ok(())
}
