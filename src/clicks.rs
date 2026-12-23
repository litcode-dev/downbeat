//! Turns the tracked beats into clicks for a metronome that follows the song.

use crate::rhythm::median;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Click {
    /// Seconds from the start of the song.
    pub at: f32,
    /// On the first beat of a bar.
    pub accent: bool,
}

/// Clicks for every beat at `bpm`, the tempo shown to the user.
pub fn along(
    beats: &[f32],
    downbeats: &[f32],
    bpm: f32,
    beats_per_bar: Option<usize>,
) -> Vec<Click> {
    let Some(gap) = median(&mut gaps(beats)) else {
        return Vec::new();
    };
    let beats = smooth(&bridge(beats, gap), gap);
    // In a slow 6/8 the tracker follows eighth notes, and only every third is a beat.
    let every = (60.0 / (bpm * gap)).round().max(1.0) as usize;
    let bar = every * beats_per_bar.unwrap_or(1);
    let starts = bar_starts(&beats, downbeats, bar);
    beats
        .iter()
        .zip(starts)
        .enumerate()
        .map(|(i, (&at, start))| (at, (i + bar - start) % bar))
        .filter(|(_, place)| place % every == 0)
        .map(|(at, place)| Click {
            at,
            accent: place == 0 && beats_per_bar.is_some(),
        })
        .collect()
}

fn gaps(beats: &[f32]) -> Vec<f32> {
    beats.windows(2).map(|w| w[1] - w[0]).collect()
}

/// Counts through short breaks, where the tracker hears nothing.
fn bridge(beats: &[f32], gap: f32) -> Vec<f32> {
    const LONGEST: f32 = 16.0;
    let mut out = Vec::with_capacity(beats.len());
    for w in beats.windows(2) {
        out.push(w[0]);
        let missed = (w[1] - w[0]) / gap;
        let count = missed.round();
        if (2.0..=LONGEST).contains(&count) && (missed - count).abs() < 0.25 {
            let step = (w[1] - w[0]) / count;
            out.extend((1..count as usize).map(|i| w[0] + i as f32 * step));
        }
    }
    out.extend(beats.last());
    out
}

/// Evens out the tracker's 20 ms time grid, which is coarse enough to hear, by putting each beat on
/// the line through its neighbours. Beats that are off it by more are played that way, and stay.
fn smooth(beats: &[f32], gap: f32) -> Vec<f32> {
    const REACH: usize = 4;
    const GRID: f32 = 0.02;
    let steady = |i: usize| ((beats[i + 1] - beats[i]) / gap - 1.0).abs() < 0.35;
    (0..beats.len())
        .map(|i| {
            let (mut from, mut to) = (i, i);
            while from > 0 && i - from < REACH && steady(from - 1) {
                from -= 1;
            }
            while to + 1 < beats.len() && to - i < REACH && steady(to) {
                to += 1;
            }
            let n = (to - from + 1) as f32;
            if n < 3.0 {
                return beats[i];
            }
            let middle = (from + to) as f32 / 2.0;
            // Relative to this beat, as precision fades late in a long song.
            let near = || (from..=to).map(|j| (j as f32 - middle, beats[j] - beats[i]));
            let mean = near().map(|(_, t)| t).sum::<f32>() / n;
            let slope =
                near().map(|(x, t)| x * t).sum::<f32>() / near().map(|(x, _)| x * x).sum::<f32>();
            let shift = mean + slope * (i as f32 - middle);
            beats[i] + if shift.abs() <= GRID { shift } else { 0.0 }
        })
        .collect()
}

/// For each beat, where bars of `bar` beats start around then, as a beat number modulo `bar`.
///
/// Single downbeats are often wrong. This finds the count that agrees with the most of them over the
/// whole song, where starting a new count, as after a dropped beat, has to be worth it.
fn bar_starts(beats: &[f32], downbeats: &[f32], bar: usize) -> Vec<usize> {
    const TOLERANCE: f32 = 0.08;
    let found: Vec<usize> = downbeats
        .iter()
        .filter_map(|&d| {
            let i = beats.partition_point(|&b| b < d - TOLERANCE);
            (beats.get(i)? - d <= TOLERANCE).then_some(i)
        })
        .collect();
    let mut is_downbeat = vec![false; beats.len()];
    found.iter().for_each(|&i| is_downbeat[i] = true);

    // The downbeats that a new count has to explain better. In 5 and 7 they're scattered, and only
    // the song as a whole shows where the bars start.
    let regular = found.windows(2).filter(|w| w[1] - w[0] == bar).count();
    let price = if regular * 2 > found.len() { 4 } else { 12 };

    // The best total so far for each count, and the count before it at every beat.
    let mut totals = vec![0i32; bar];
    let mut before = Vec::with_capacity(beats.len());
    let best = |totals: &[i32]| (0..bar).rev().max_by_key(|&c| totals[c]).unwrap_or(0);
    for (i, &downbeat) in is_downbeat.iter().enumerate() {
        let leader = best(&totals);
        let fresh = totals[leader] - price;
        let step = |c: usize| if totals[c] >= fresh { c } else { leader };
        before.push((0..bar).map(step).collect::<Vec<_>>());
        totals.iter_mut().for_each(|t| *t = (*t).max(fresh));
        totals[i % bar] += downbeat as i32;
    }
    let mut count = best(&totals);
    let mut starts: Vec<usize> = before
        .iter()
        .rev()
        .map(|from| {
            let now = count;
            count = from[now];
            now
        })
        .collect();
    starts.reverse();
    starts
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Beats on the tracker's 20 ms grid.
    fn grid(bpm: f32, count: usize) -> Vec<f32> {
        (0..count)
            .map(|i| (i as f32 * 60.0 / bpm * 50.0).round() / 50.0)
            .collect()
    }

    fn every(beats: &[f32], bar: usize) -> Vec<f32> {
        beats.iter().copied().step_by(bar).collect()
    }

    fn accents(clicks: &[Click]) -> Vec<usize> {
        let accented = clicks.iter().enumerate().filter(|(_, c)| c.accent);
        accented.map(|(i, _)| i).collect()
    }

    #[test]
    fn clicks_are_steadier_than_the_grid() {
        let beats = grid(97.4, 200);
        let clicks = along(&beats, &every(&beats, 4), 97.4, Some(4));
        assert_eq!(clicks.len(), 200);
        for (i, click) in clicks.iter().enumerate() {
            let truth = i as f32 * 60.0 / 97.4;
            assert!((click.at - truth).abs() < 0.007, "beat {i}: {click:?}");
        }
        assert_eq!(accents(&clicks), (0..200).step_by(4).collect::<Vec<_>>());
    }

    #[test]
    fn wrong_downbeats_are_outvoted() {
        let beats = grid(170.0, 100);
        let mut downbeats = every(&beats, 5);
        downbeats.extend([beats[7], beats[23], beats[41], beats[42]]);
        downbeats.sort_by(f32::total_cmp);
        let clicks = along(&beats, &downbeats, 170.0, Some(5));
        assert_eq!(accents(&clicks), (0..100).step_by(5).collect::<Vec<_>>());
    }

    /// As the network does in *Take Five*: a quarter on the first beat, the rest anywhere.
    #[test]
    fn scattered_downbeats_give_a_steady_count() {
        let beats = grid(170.0, 900);
        let scattered = (0..900).filter(|i| match i % 5 {
            0 => i % 25 != 0,
            place => (i * 7919 + place * 31) % 97 < 58,
        });
        let downbeats: Vec<f32> = scattered.map(|i| beats[i]).collect();
        let clicks = along(&beats, &downbeats, 170.0, Some(5));
        assert_eq!(accents(&clicks), (0..900).step_by(5).collect::<Vec<_>>());
    }

    #[test]
    fn gets_back_in_step_after_a_dropped_beat() {
        let beats = grid(120.0, 200);
        // One bar of 3 after 25 bars of 4.
        let downbeats: Vec<f32> = (0..25)
            .map(|b| beats[b * 4])
            .chain((0..25).map(|b| beats[99 + b * 4]))
            .collect();
        let found = accents(&along(&beats, &downbeats, 120.0, Some(4)));
        assert!(found.iter().filter(|&&i| i < 96).all(|i| i % 4 == 0));
        assert!(found.iter().filter(|&&i| i > 102).all(|i| i % 4 == 3));
    }

    #[test]
    fn counts_through_a_break() {
        let mut beats = grid(120.0, 64);
        beats.drain(20..27);
        let clicks = along(&beats, &every(&grid(120.0, 64), 4), 120.0, Some(4));
        assert_eq!(clicks.len(), 64);
        assert!((clicks[23].at - 11.5).abs() < 0.01);
        assert!(clicks[24].accent);
    }

    #[test]
    fn six_eight_clicks_twice_a_bar() {
        // Eighth notes at 210 a minute, felt as 70 beats a minute.
        let beats = grid(210.0, 120);
        let clicks = along(&beats, &every(&beats, 6), 70.0, Some(2));
        assert_eq!(clicks.len(), 40);
        assert_eq!(accents(&clicks), (0..40).step_by(2).collect::<Vec<_>>());
    }

    #[test]
    fn no_beats_no_clicks() {
        assert!(along(&[], &[], 120.0, None).is_empty());
        let beats = grid(120.0, 20);
        assert!(accents(&along(&beats, &[], 120.0, None)).is_empty());
    }
}
