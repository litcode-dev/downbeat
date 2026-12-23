//! Turns beat and downbeat times into a tempo and a time signature.

use std::fmt;

/// Fewest beats that say anything about tempo or metre.
const MIN_BEATS: usize = 6;
/// Beats per tempo reading when following a tempo over time.
const TEMPO_WINDOW: usize = 16;
/// Above this many beats a minute, an odd metre is conventionally written in eighths.
const EIGHTHS_ABOVE_BPM: f32 = 200.0;
/// Above this many beats a minute, three to a bar may be heard as half a bar of 6/8.
const WALTZ_BELOW_BPM: f32 = 135.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tempo {
    pub bpm: f32,
    /// Slowest and fastest stretches, if the tempo isn't steady.
    pub range: Option<(f32, f32)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Signature {
    pub top: u32,
    pub bottom: u32,
}

impl fmt::Display for Signature {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}/{}", self.top, self.bottom)
    }
}

/// What the beat network heard, frame by frame: `bands` log energies per frame.
#[derive(Clone, Copy)]
pub struct Spectrogram<'a> {
    pub data: &'a [f32],
    pub bands: usize,
    pub fps: f32,
}

const fn sig(top: u32, bottom: u32) -> Signature {
    Signature { top, bottom }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Meter {
    pub signature: Signature,
    /// Beats felt per bar; 2 for 6/8.
    pub beats_per_bar: usize,
    /// Another common way to write the same rhythm.
    pub alternative: Option<Signature>,
    /// Share of the song, 0 to 1, that fits this bar length.
    pub agreement: f32,
}

/// Tempo and time signature from beat and downbeat times in seconds.
pub fn read(
    beats: &[f32],
    downbeats: &[f32],
    sound: Spectrogram,
) -> (Option<Tempo>, Option<Meter>) {
    let Some(mut tempo) = tempo(beats) else {
        return (None, None);
    };
    let frames = Frames::new(sound);
    let counted =
        repeating_odd_bar(beats, &frames).or_else(|| bar_length(&bar_lengths(beats, downbeats)));
    let Some((count, agreement)) = counted else {
        return (Some(tempo), None);
    };

    let triplets = divides_in_three(beats, &frames);
    let (signature, alternative) = notate(count, tempo.bpm, triplets);
    let mut beats_per_bar = count;
    if count == 2 && !triplets {
        beats_per_bar = 4;
    } else if count == 6 {
        // The tracker followed the eighth notes of 6/8, but it's felt in two.
        beats_per_bar = 2;
        tempo.bpm /= 3.0;
        tempo.range = tempo.range.map(|(low, high)| (low / 3.0, high / 3.0));
    }
    (
        Some(tempo),
        Some(Meter {
            signature,
            beats_per_bar,
            alternative,
            agreement,
        }),
    )
}

fn tempo(beats: &[f32]) -> Option<Tempo> {
    if beats.len() < MIN_BEATS {
        return None;
    }
    let mut gaps: Vec<f32> = beats.windows(2).map(|w| w[1] - w[0]).collect();
    let typical = median(&mut gaps)?;

    // Stretches with a consistent beat; a break or a tracking slip starts a new one.
    let steady = |w: &[f32]| ((w[1] - w[0]) / typical - 1.0).abs() < 0.35;
    let mut readings: Vec<f32> = Vec::new();
    let mut runs: Vec<&[f32]> = Vec::new();
    let mut start = 0;
    for i in 1..=beats.len() {
        if i == beats.len() || !steady(&beats[i - 1..=i]) {
            runs.push(&beats[start..i]);
            start = i;
        }
    }
    for run in &runs {
        readings.extend(run.windows(TEMPO_WINDOW).step_by(4).map(bpm_of));
    }
    if readings.is_empty() {
        let longest = runs
            .into_iter()
            .max_by_key(|r| r.len())
            .filter(|r| r.len() >= 3);
        let bpm = longest.map_or(60.0 / typical, bpm_of);
        return Some(Tempo { bpm, range: None });
    }

    let bpm = median(&mut readings)?; // sorts
    let at = |q: f32| readings[((readings.len() - 1) as f32 * q).round() as usize];
    let (low, high) = (at(0.05), at(0.95));
    if (high - low) / bpm > 0.05 {
        return Some(Tempo {
            bpm,
            range: Some((low, high)),
        });
    }
    // Steady song: the longest run spans the most time, so its slope is the most precise.
    let longest = runs.into_iter().max_by_key(|r| r.len())?;
    let precise = bpm_of(longest);
    let agrees = (precise / bpm - 1.0).abs() < 0.02;
    Some(Tempo {
        bpm: if agrees { precise } else { bpm },
        range: None,
    })
}

/// Least-squares tempo of evenly counted beats. Averages out the tracker's 20 ms time grid.
fn bpm_of(beats: &[f32]) -> f32 {
    let n = beats.len() as f64;
    let mean_i = (n - 1.0) / 2.0;
    let mean_t = beats.iter().map(|&t| t as f64).sum::<f64>() / n;
    let (mut num, mut den) = (0.0, 0.0);
    for (i, &t) in beats.iter().enumerate() {
        let di = i as f64 - mean_i;
        num += di * (t as f64 - mean_t);
        den += di * di;
    }
    (60.0 * den / num) as f32
}

pub(crate) fn median(values: &mut [f32]) -> Option<f32> {
    values.sort_by(f32::total_cmp);
    values.get(values.len() / 2).copied()
}

/// Number of beats between each pair of neighbouring downbeats.
fn bar_lengths(beats: &[f32], downbeats: &[f32]) -> Vec<usize> {
    let mut indices: Vec<usize> = downbeats
        .iter()
        .filter_map(|&d| {
            let i = beats.partition_point(|&b| b < d - 0.07);
            (i < beats.len() && (beats[i] - d).abs() <= 0.07).then_some(i)
        })
        .collect();
    indices.dedup();
    indices.windows(2).map(|w| w[1] - w[0]).collect()
}

/// The prevailing bar length and the share of beats that fit it.
fn bar_length(bars: &[usize]) -> Option<(usize, f32)> {
    let total: usize = bars.iter().sum();
    if bars.len() < 2 {
        return None;
    }
    // A missed downbeat makes one bar look like two, so multiples count as half a vote.
    let support = |n: usize| -> f32 {
        bars.iter()
            .map(|&len| match len {
                _ if len == n => len as f32,
                _ if len % n == 0 => 0.5 * len as f32,
                _ => 0.0,
            })
            .sum()
    };
    let best = (2..=13).max_by(|&a, &b| support(a).total_cmp(&support(b)))?;
    let exact: usize = bars.iter().filter(|&&len| len == best).sum();
    (exact > 0).then(|| (best, exact as f32 / total as f32))
}

/// The spectrogram averaged into a few bands, and how much each band rises from frame to frame.
struct Frames {
    levels: Vec<[f32; Self::BANDS]>,
    rises: Vec<[f32; Self::BANDS]>,
    fps: f32,
}

impl Frames {
    const BANDS: usize = 16;

    fn new(sound: Spectrogram) -> Self {
        let width = sound.bands / Self::BANDS;
        let levels: Vec<[f32; Self::BANDS]> = sound
            .data
            .chunks_exact(sound.bands)
            .map(|f| {
                std::array::from_fn(|b| f[b * width..][..width].iter().sum::<f32>() / width as f32)
            })
            .collect();
        let rises = (0..levels.len())
            .map(|i| std::array::from_fn(|b| (levels[i][b] - levels[i.max(1) - 1][b]).max(0.0)))
            .collect();
        Self {
            levels,
            rises,
            fps: sound.fps,
        }
    }

    /// The largest rise in each band over a range of frames.
    fn peak_rises(&self, from: usize, to: usize) -> [f32; Self::BANDS] {
        let to = to.min(self.rises.len());
        let range = self.rises.get(from.min(to)..to).unwrap_or(&[]);
        std::array::from_fn(|b| range.iter().fold(0.0, |max, f| f[b].max(max)))
    }

    /// What happens during one beat: level and onsets in each quarter of it.
    fn describe_beat(&self, start: f32, end: f32) -> Vec<f32> {
        const PARTS: usize = 4;
        let at = |part: usize| {
            ((start + (end - start) * part as f32 / PARTS as f32) * self.fps).round() as usize
        };
        let mut out = Vec::with_capacity(PARTS * Self::BANDS * 2);
        for part in 0..PARTS {
            let from = at(part).min(self.levels.len() - 1);
            let to = at(part + 1).clamp(from + 1, self.levels.len());
            for b in 0..Self::BANDS {
                let sum: f32 = self.levels[from..to].iter().map(|f| f[b]).sum();
                out.push(sum / (to - from) as f32);
            }
            // Onsets matter more than level for rhythm, hence the weight.
            out.extend(self.peak_rises(from.max(1) - 1, from + 3).map(|r| 2.0 * r));
        }
        out
    }
}

/// Finds bars of 5 or 7 from the music repeating itself every 5 or 7 beats.
///
/// The network behind the downbeats learnt mostly from 4/4 and 3/4 and scatters its downbeats in odd
/// metres, but riffs and drum patterns still repeat every bar. Songs are judged in sections, as many
/// move between metres. Returns the bar length and the share of sections that show it.
fn repeating_odd_bar(beats: &[f32], frames: &Frames) -> Option<(usize, f32)> {
    const MIN_BEATS: usize = 40;
    const SECTION: usize = 64;
    /// Real odd metres showed in 31% of sections or more, everything else tested in none.
    const MIN_SHARE: f32 = 0.2;
    if beats.len() < MIN_BEATS || frames.levels.is_empty() {
        return None;
    }
    let described: Vec<Vec<f32>> = beats
        .windows(2)
        .map(|w| frames.describe_beat(w[0], w[1]))
        .collect();
    let last = described.len().saturating_sub(SECTION);
    let sections: Vec<Vec<f32>> = (0..=last)
        .step_by(SECTION / 2)
        .map(|i| similarity_by_lag(&described[i..(i + SECTION).min(described.len())]))
        .collect();
    [5, 7]
        .into_iter()
        .map(|n| {
            let votes = sections.iter().filter(|s| repeats_every(n, s)).count();
            (n, votes as f32 / sections.len() as f32)
        })
        .filter(|(_, share)| *share >= MIN_SHARE)
        .max_by(|a, b| a.1.total_cmp(&b.1))
}

/// True if beats resemble those `n` later more than at any ordinary bar length.
fn repeats_every(n: usize, similarity: &[f32]) -> bool {
    /// A steady pulse is equally alike at every lag; anything less than this is rounding.
    const LEAD: f32 = 0.04;
    let twice = 0.6 * similarity[n] + 0.4 * similarity[2 * n];
    let ordinary = [2, 3, 4, 6, 8]
        .map(|k| similarity[k])
        .into_iter()
        .fold(f32::MIN, f32::max);
    similarity[n].min(twice) > ordinary + LEAD
}

/// How alike beats are to those `lag` beats later, from -1 to 1, for each lag up to 14.
fn similarity_by_lag(beats: &[Vec<f32>]) -> Vec<f32> {
    const MAX_LAG: usize = 14;
    const TREND: usize = 32;
    // Take away the surrounding average, so verses and choruses don't count as similarity.
    let normalized: Vec<Vec<f32>> = (0..beats.len())
        .map(|i| {
            let near = &beats[i.saturating_sub(TREND / 2)..(i + TREND / 2).min(beats.len())];
            let mut beat = beats[i].clone();
            for (d, x) in beat.iter_mut().enumerate() {
                *x -= near.iter().map(|b| b[d]).sum::<f32>() / near.len() as f32;
            }
            let norm = beat.iter().map(|x| x * x).sum::<f32>().sqrt() + 1e-9;
            beat.iter_mut().for_each(|x| *x /= norm);
            beat
        })
        .collect();
    (0..=MAX_LAG)
        .map(|lag| {
            let pairs = normalized.iter().zip(normalized.iter().skip(lag));
            let sum: f32 = pairs
                .map(|(a, b)| a.iter().zip(b).map(|(x, y)| x * y).sum::<f32>())
                .sum();
            sum / normalized.len().saturating_sub(lag).max(1) as f32
        })
        .collect()
}

/// True if notes fall on both thirds of the beat more than on its half: a 6/8 or 12/8 feel.
/// Swing only fills the last third, so it doesn't count.
fn divides_in_three(beats: &[f32], frames: &Frames) -> bool {
    let strength = |phase: f32| -> f32 {
        beats
            .windows(2)
            .map(|w| {
                let at = ((w[0] + phase * (w[1] - w[0])) * frames.fps).round() as usize;
                frames.peak_rises(at.max(1) - 1, at + 2).iter().sum::<f32>()
            })
            .sum()
    };
    let half = strength(0.5);
    strength(1.0 / 3.0) > half && strength(2.0 / 3.0) > half
}

/// Conventional notation for a bar of `n` beats, and a common alternative.
fn notate(n: usize, bpm: f32, triplets: bool) -> (Signature, Option<Signature>) {
    let count = n as u32;
    let fast = bpm > EIGHTHS_ABOVE_BPM;
    match (n, triplets) {
        (2, true) => (sig(6, 8), Some(sig(2, 4))),
        (3, true) => (sig(9, 8), Some(sig(3, 4))),
        (4, true) => (sig(12, 8), Some(sig(6, 8))),
        // Two plain beats are nearly always half of a 4/4 bar.
        (2, false) => (sig(4, 4), Some(sig(2, 4))),
        (3, false) if bpm > WALTZ_BELOW_BPM => (sig(3, 4), Some(sig(6, 8))),
        (3 | 4, false) => (sig(count, 4), None),
        (6, _) => (sig(6, 8), Some(sig(3, 4))),
        (8, _) => (sig(4, 4), Some(sig(8, 8))),
        (9 | 12, _) => (sig(count, 8), None),
        (_, _) if fast => (sig(count, 8), Some(sig(count, 4))),
        (_, _) => (sig(count, 4), Some(sig(count, 8))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FPS: f32 = 50.0;

    /// Beats at `bpm` on the tracker's 20 ms grid, with a downbeat at the start of each bar.
    fn song(bpm: f32, bars: &[usize]) -> (Vec<f32>, Vec<f32>) {
        let time = |i: usize| ((i as f32 * 60.0 / bpm) * FPS).round() / FPS;
        let (mut downbeats, mut i) = (Vec::new(), 0);
        for len in bars {
            downbeats.push(time(i));
            i += len;
        }
        ((0..i).map(time).collect(), downbeats)
    }

    const BANDS: usize = 128;

    /// A spectrogram with a short hit in band `pitch(beat)` on each beat, and softer ones at
    /// `phases` within it.
    fn sound(beats: &[f32], phases: &[f32], pitch: impl Fn(usize) -> usize) -> Vec<f32> {
        let frames = (beats.last().unwrap() * FPS) as usize + 8;
        let mut out = vec![0.0; frames * BANDS];
        for (i, w) in beats.windows(2).enumerate() {
            for (phase, level) in phases.iter().map(|p| (*p, 2.0)).chain([(0.0, 3.0)]) {
                let frame = ((w[0] + phase * (w[1] - w[0])) * FPS).round() as usize;
                let band = if phase == 0.0 { 8 * pitch(i) } else { 120 };
                for (f, fade) in [(0, 1.0), (1, 0.5)] {
                    out[(frame + f) * BANDS + band..][..8].fill(level * fade);
                }
            }
        }
        out
    }

    fn read_sound(beats: &[f32], downbeats: &[f32], data: &[f32]) -> (Tempo, Meter) {
        let (tempo, meter) = read(
            beats,
            downbeats,
            Spectrogram {
                data,
                bands: BANDS,
                fps: FPS,
            },
        );
        (tempo.unwrap(), meter.unwrap())
    }

    fn signature(bpm: f32, bars: &[usize], phases: &[f32]) -> Signature {
        let (beats, downbeats) = song(bpm, bars);
        // The first beat of each bar is lower than the rest, as a kick drum would be.
        let data = sound(&beats, phases, |i| if i % bars[0] == 0 { 1 } else { 9 });
        read_sound(&beats, &downbeats, &data).1.signature
    }

    #[test]
    fn tempo_is_finer_than_the_frame_grid() {
        for bpm in [61.3, 97.4, 128.0, 174.5] {
            let (beats, _) = song(bpm, &[4; 30]);
            let found = tempo(&beats).unwrap();
            assert!(
                (found.bpm - bpm).abs() < 0.1,
                "{bpm} came out as {}",
                found.bpm
            );
            assert_eq!(found.range, None);
        }
    }

    #[test]
    fn tempo_survives_a_break_and_missed_beats() {
        let (mut beats, _) = song(120.0, &[4; 40]);
        beats.drain(60..75);
        beats.remove(20);
        assert!((tempo(&beats).unwrap().bpm - 120.0).abs() < 0.2);
    }

    #[test]
    fn changing_tempo_reports_a_range() {
        let (mut beats, _) = song(100.0, &[4; 15]);
        let end = beats.last().unwrap() + 0.5;
        beats.extend(song(120.0, &[4; 15]).0.iter().map(|b| b + end));
        let (low, high) = tempo(&beats).unwrap().range.unwrap();
        assert!((low - 100.0).abs() < 1.0 && (high - 120.0).abs() < 1.0);
    }

    #[test]
    fn too_few_beats_give_no_answer() {
        assert_eq!(tempo(&[]), None);
        assert_eq!(tempo(&[0.5, 1.0]), None);
        let silence = Spectrogram {
            data: &[],
            bands: BANDS,
            fps: FPS,
        };
        assert_eq!(read(&[0.5, 1.0], &[0.5], silence), (None, None));
        let (beats, _) = song(120.0, &[4; 12]);
        assert_eq!(read(&beats, &[], silence).1, None);
    }

    #[test]
    fn simple_and_odd_metres() {
        assert_eq!(signature(120.0, &[4; 12], &[0.5]), sig(4, 4));
        assert_eq!(signature(120.0, &[3; 12], &[0.5]), sig(3, 4));
        assert_eq!(signature(170.0, &[5; 12], &[0.5]), sig(5, 4));
        assert_eq!(signature(120.0, &[7; 12], &[0.5]), sig(7, 4));
        assert_eq!(signature(280.0, &[7; 12], &[]), sig(7, 8));
    }

    #[test]
    fn triplet_division_is_compound_but_swing_is_not() {
        let thirds = [1.0 / 3.0, 2.0 / 3.0];
        assert_eq!(signature(70.0, &[2; 12], &thirds), sig(6, 8));
        assert_eq!(signature(70.0, &[4; 12], &thirds), sig(12, 8));
        assert_eq!(signature(120.0, &[4; 12], &[2.0 / 3.0]), sig(4, 4));
    }

    #[test]
    fn two_plain_beats_are_four_four() {
        assert_eq!(signature(95.0, &[2; 24], &[0.5]), sig(4, 4));
    }

    #[test]
    fn six_eight_tracked_in_eighths_is_felt_in_two() {
        let (beats, downbeats) = song(189.0, &[6; 12]);
        let (tempo, meter) = read_sound(&beats, &downbeats, &sound(&beats, &[], |_| 0));
        assert!((tempo.bpm - 63.0).abs() < 0.1);
        assert_eq!((meter.signature, meter.beats_per_bar), (sig(6, 8), 2));
    }

    #[test]
    fn missed_downbeats_do_not_double_the_bar() {
        assert_eq!(
            signature(120.0, &[4, 8, 4, 8, 4, 8, 4, 4], &[0.5]),
            sig(4, 4)
        );
        assert_eq!(signature(120.0, &[3, 6, 3, 3, 6, 3, 3], &[0.5]), sig(3, 4));
    }

    #[test]
    fn odd_bars_are_found_by_repetition_despite_wrong_downbeats() {
        // The network marks every other beat, but the riff comes round every 5 or 7.
        let pitches = [1, 9, 4, 13, 6, 11, 3];
        for n in [5, 7] {
            let (beats, downbeats) = song(168.0, &[2; 100]);
            let data = sound(&beats, &[0.5], |i| pitches[i % n]);
            let (_, meter) = read_sound(&beats, &downbeats, &data);
            assert_eq!(meter.signature, sig(n as u32, 4));
        }
    }

    #[test]
    fn a_repeating_four_beat_riff_stays_four_four() {
        let (beats, downbeats) = song(120.0, &[4; 50]);
        let data = sound(&beats, &[0.5], |i| [1, 9, 4, 13][i % 4]);
        assert_eq!(read_sound(&beats, &downbeats, &data).1.signature, sig(4, 4));
    }
}
