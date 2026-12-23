//! Musical key detection.

use std::fmt;

use stratum_dsp::AnalysisConfig;

use crate::audio::Audio;

/// The usual spelling of each key, by semitones above C.
const MAJOR: [&str; 12] = [
    "C", "D♭", "D", "E♭", "E", "F", "F♯", "G", "A♭", "A", "B♭", "B",
];
const MINOR: [&str; 12] = [
    "C", "C♯", "D", "E♭", "E", "F", "F♯", "G", "G♯", "A", "B♭", "B",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Key {
    /// Semitones above C, 0 to 11.
    pub tonic: u8,
    pub minor: bool,
}

impl Key {
    pub fn tonic_name(self) -> &'static str {
        (if self.minor { MINOR } else { MAJOR })[self.tonic as usize]
    }

    pub fn mode_name(self) -> &'static str {
        if self.minor { "minor" } else { "major" }
    }

    /// The key on the same note in the other mode: C minor for C major.
    pub fn parallel(self) -> Key {
        Key {
            minor: !self.minor,
            ..self
        }
    }

    /// The key with the same notes: A minor for C major.
    pub fn relative(self) -> Key {
        let shift = if self.minor { 3 } else { 9 };
        Key {
            tonic: (self.tonic + shift) % 12,
            minor: !self.minor,
        }
    }
}

impl fmt::Display for Key {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} {}", self.tonic_name(), self.mode_name())
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct KeyResult {
    pub key: Key,
    /// From 0 to 1. Accuracy rises with it.
    pub confidence: f32,
}

pub fn detect(audio: &Audio) -> Option<KeyResult> {
    // Too quiet or too short to have a key is an error to the library, but not to us.
    let config = AnalysisConfig::default();
    let found = stratum_dsp::analyze_key(&audio.samples, audio.rate, &config).ok()?;
    found.key.map(|key| {
        let (tonic, minor) = match key {
            stratum_dsp::Key::Major(tonic) => (tonic, false),
            stratum_dsp::Key::Minor(tonic) => (tonic, true),
        };
        KeyResult {
            key: Key {
                tonic: tonic as u8,
                minor,
            },
            confidence: found.key_confidence,
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relatives_share_a_signature() {
        let c_major = Key {
            tonic: 0,
            minor: false,
        };
        assert_eq!(c_major.relative().to_string(), "A minor");
        assert_eq!(c_major.relative().relative(), c_major);
        assert_eq!(
            Key {
                tonic: 6,
                minor: true
            }
            .relative()
            .to_string(),
            "A major"
        );
    }

    #[test]
    fn hears_a_plain_cadence() {
        // I IV V I in E flat major, with a few harmonics.
        let rate = 22_050;
        let chords = [[63, 67, 70], [56, 60, 63], [58, 62, 65], [63, 67, 70]];
        let samples = (0..rate as usize * 12)
            .map(|i| {
                let t = i as f32 / rate as f32;
                let chord = chords[(t / 1.0) as usize % 4];
                chord
                    .iter()
                    .flat_map(|&note| (1..=3).map(move |h| (note, h as f32)))
                    .map(|(note, h)| {
                        let hz = 440.0 * 2f32.powf((note as f32 - 69.0) / 12.0) * h;
                        (std::f32::consts::TAU * hz * t).sin() * 0.05 / h
                    })
                    .sum()
            })
            .collect();
        let audio = Audio {
            samples,
            rate,
            truncated: false,
        };
        assert_eq!(detect(&audio).unwrap().key.to_string(), "E♭ major");
    }
}
