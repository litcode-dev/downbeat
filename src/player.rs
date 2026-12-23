//! Plays a song, with or without a metronome.

use std::f32::consts::TAU;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::thread;

use anyhow::{Context, Result, bail};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{Device, ErrorKind, FromSample, SampleFormat, SizedSample, Stream, StreamConfig};

use crate::audio::{self, MAX_SECONDS};
use crate::clicks::Click;

/// What there is to play for one song.
pub struct Sound {
    pub path: PathBuf,
    pub clicks: Arc<[Click]>,
    /// Beats per minute, for the metronome on its own.
    pub bpm: Option<f32>,
    pub beats_per_bar: usize,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Status {
    pub playing: bool,
    pub metronome: bool,
    /// Seconds from the start.
    pub position: f32,
}

/// Holds at most one song.
#[derive(Default)]
pub struct Player {
    loaded: bool,
    path: PathBuf,
    mixer: Arc<Mutex<Mixer>>,
    /// Open only while there's something to hear.
    output: Option<Output>,
    /// Why the last attempt to play failed.
    error: Option<String>,
    /// For tests: everything works, but nothing is sent to the speakers.
    #[cfg(test)]
    pub silent: bool,
}

struct Output {
    _stream: Stream,
    /// The device went away.
    lost: Arc<AtomicBool>,
}

impl Player {
    pub fn status(&self) -> Status {
        let mixer = self.mixer();
        Status {
            playing: mixer.playing,
            metronome: mixer.metronome,
            position: mixer.position as f32,
        }
    }

    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    /// Gets a song ready to play, if there's none yet.
    pub fn load(&mut self, sound: impl FnOnce() -> Sound) {
        if self.loaded {
            return;
        }
        self.loaded = true;
        let sound = sound();
        self.path = sound.path;
        let mut mixer = self.mixer();
        mixer.clicks = sound.clicks;
        mixer.beat = sound.bpm.map(|bpm| 60.0 / bpm as f64);
        mixer.beats_per_bar = sound.beats_per_bar;
    }

    /// Stops and forgets the song.
    pub fn unload(&mut self) {
        self.loaded = false;
        self.error = None;
        let mut mixer = self.mixer();
        let rate = mixer.rate;
        let old = std::mem::take(&mut *mixer);
        mixer.rate = rate;
        // Freeing the song takes a while, and the speakers mustn't wait for it.
        drop(mixer);
        drop(old);
    }

    /// Plays from `position`, or from where it was stopped.
    pub fn play(&mut self, position: Option<f32>) {
        self.error = None;
        let missing = self.mixer().track.is_none();
        let track = missing.then(|| Track::decode(self.path.clone()));
        let mut mixer = self.mixer();
        if let Some(track) = track {
            mixer.track = Some(track);
        }
        if let Some(position) = position {
            mixer.seek(position);
        }
        mixer.playing = true;
        drop(mixer);
        self.open_output();
    }

    pub fn stop(&mut self) {
        self.mixer().playing = false;
    }

    pub fn set_metronome(&mut self, on: bool) {
        self.error = None;
        self.mixer().metronome = on;
        if on {
            self.open_output();
        }
    }

    /// Call this regularly. Returns true if there's something moving to show.
    pub fn update(&mut self) -> bool {
        let mut mixer = self.mixer();
        let failed = mixer.track.as_ref().and_then(|t| t.error.get().cloned());
        if failed.is_some() {
            // Forget it, so that playing again tries again.
            mixer.track = None;
            mixer.playing = false;
        }
        let (playing, active) = (mixer.playing, mixer.is_active());
        drop(mixer);
        if failed.is_some() {
            self.error = failed;
        }
        let lost = |o: &Output| o.lost.load(Ordering::Relaxed);
        if !active {
            self.output = None;
        } else if self.output.as_ref().is_some_and(lost) {
            self.output = None;
            self.open_output();
        }
        playing || !active && self.output.is_some()
    }

    fn mixer(&self) -> MutexGuard<'_, Mixer> {
        self.mixer.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn open_output(&mut self) {
        #[cfg(test)]
        if self.silent {
            self.mixer().rate = 48_000.0;
            return;
        }
        if self.output.is_some() {
            return;
        }
        match Output::open(&self.mixer) {
            Ok(output) => self.output = Some(output),
            Err(e) => {
                let mut mixer = self.mixer();
                mixer.playing = false;
                mixer.metronome = false;
                drop(mixer);
                self.error = Some(e.to_string());
            }
        }
    }
}

impl Output {
    fn open(mixer: &Arc<Mutex<Mixer>>) -> Result<Self> {
        let device = cpal::default_host()
            .default_output_device()
            .context("No speakers or headphones were found.")?;
        let config = device
            .default_output_config()
            .context("The sound output couldn't be opened.")?;
        let lost = Arc::new(AtomicBool::new(false));
        let format = config.sample_format();
        let config = config.config();
        mixer.lock().unwrap_or_else(|e| e.into_inner()).rate = config.sample_rate as f64;
        let start = match format {
            SampleFormat::F32 => start::<f32>,
            SampleFormat::I32 => start::<i32>,
            SampleFormat::I16 => start::<i16>,
            SampleFormat::U8 => start::<u8>,
            _ => bail!("This kind of sound output isn't supported."),
        };
        let stream = start(&device, config, mixer.clone(), lost.clone())
            .context("The sound output couldn't be opened.")?;
        Ok(Self {
            _stream: stream,
            lost,
        })
    }
}

fn start<T: SizedSample + FromSample<f32>>(
    device: &Device,
    config: StreamConfig,
    mixer: Arc<Mutex<Mixer>>,
    lost: Arc<AtomicBool>,
) -> Result<Stream, cpal::Error> {
    let channels = config.channels as usize;
    let fill = move |out: &mut [T], _: &cpal::OutputCallbackInfo| {
        let mut mixer = mixer.lock().unwrap_or_else(|e| e.into_inner());
        for frame in out.chunks_mut(channels) {
            let [left, right] = mixer.next();
            let mono = (left + right) / 2.0;
            for (i, sample) in frame.iter_mut().enumerate() {
                let value = match i {
                    0 if channels == 1 => mono,
                    0 => left,
                    1 => right,
                    _ => 0.0,
                };
                *sample = T::from_sample(value);
            }
        }
    };
    let on_error = move |e: cpal::Error| match e.kind() {
        // Playing goes on after these.
        ErrorKind::Xrun | ErrorKind::RealtimeDenied | ErrorKind::DeviceChanged => {}
        _ => lost.store(true, Ordering::Relaxed),
    };
    let stream = device.build_output_stream(config, fill, on_error, None)?;
    stream.play()?;
    Ok(stream)
}

/// A song in memory, playable while it's still being decoded.
struct Track {
    /// Zero until the first chunk is there.
    rate: AtomicU32,
    /// 16-bit stereo, about 10 MB a minute. All chunks but the last have [`CHUNK`] frames.
    chunks: Vec<OnceLock<Vec<[i16; 2]>>>,
    /// Number of frames, once all are decoded.
    length: OnceLock<usize>,
    error: OnceLock<String>,
}

const CHUNK: usize = 1 << 15;

impl Track {
    fn new() -> Self {
        const HIGHEST_RATE: usize = 192_000;
        let chunks = MAX_SECONDS * HIGHEST_RATE / CHUNK + 1;
        Self {
            rate: AtomicU32::new(0),
            chunks: (0..chunks).map(|_| OnceLock::new()).collect(),
            length: OnceLock::new(),
            error: OnceLock::new(),
        }
    }

    /// Starts decoding in the background. Stops early if nobody holds the track any more.
    fn decode(path: PathBuf) -> Arc<Self> {
        let track = Arc::new(Self::new());
        let shared = track.clone();
        thread::spawn(move || {
            if let Err(e) = shared.fill(&path) {
                let _ = shared.error.set(e.to_string());
            }
        });
        track
    }

    fn fill(self: &Arc<Self>, path: &std::path::Path) -> Result<()> {
        let mut chunk = Vec::with_capacity(CHUNK);
        let mut full = 0;
        audio::read(path, |samples, channels, rate| {
            self.rate.store(rate, Ordering::Release);
            // As much as was analysed, so the beats and the picture cover all of it.
            let longest = MAX_SECONDS * rate as usize;
            for frame in samples.chunks_exact(channels) {
                if full * CHUNK + chunk.len() >= longest || full == self.chunks.len() {
                    return Ok(false);
                }
                chunk.push(stereo(frame));
                if chunk.len() == CHUNK {
                    let next = Vec::with_capacity(CHUNK);
                    let _ = self.chunks[full].set(std::mem::replace(&mut chunk, next));
                    full += 1;
                }
            }
            Ok(Arc::strong_count(self) > 1)
        })?;
        let length = full * CHUNK + chunk.len();
        if length == 0 {
            bail!("There's no audio in that file.");
        }
        if let Some(last) = self.chunks.get(full) {
            let _ = last.set(chunk);
        }
        let _ = self.length.set(length);
        Ok(())
    }

    /// None if that frame isn't decoded yet. Silent outside the song.
    fn frame(&self, i: isize) -> Option<[f32; 2]> {
        let outside = |i: usize| self.length.get().is_some_and(|&n| i >= n);
        let Some(i) = usize::try_from(i).ok().filter(|&i| !outside(i)) else {
            return Some([0.0; 2]);
        };
        let frame = self.chunks.get(i / CHUNK)?.get()?.get(i % CHUNK)?;
        Some(frame.map(|s| s as f32 / 32_768.0))
    }
}

fn stereo(frame: &[f32]) -> [i16; 2] {
    let pair = match *frame {
        [left, right] => [left, right],
        _ => [frame.iter().sum::<f32>() / frame.len() as f32; 2],
    };
    pair.map(|s| (s * 32_767.0).round() as i16)
}

/// Converts between sample rates by band-limited interpolation.
struct Resampler {
    from: u32,
    to: f64,
    /// Weights of the [`Self::TAPS`] frames around a point, for each of [`Self::STEPS`] places
    /// between two frames.
    weights: Vec<[f32; Self::TAPS]>,
}

impl Resampler {
    const TAPS: usize = 32;
    const STEPS: usize = 512;

    fn new(from: u32, to: f64) -> Self {
        use std::f64::consts::PI;
        // Going down, tones too high for the new rate have to be left out.
        let cutoff = (to / from as f64).min(1.0);
        let half = Self::TAPS as f64 / 2.0;
        let weights = (0..Self::STEPS)
            .map(|step| {
                let between = step as f64 / Self::STEPS as f64;
                let raw: [f64; Self::TAPS] = std::array::from_fn(|tap| {
                    let x = tap as f64 - (half - 1.0) - between;
                    let sinc = match x * cutoff * PI {
                        0.0 => 1.0,
                        a => a.sin() / a,
                    };
                    let window = 0.5 + 0.5 * (PI * x / half).cos();
                    sinc * window
                });
                let sum: f64 = raw.iter().sum();
                raw.map(|w| (w / sum) as f32)
            })
            .collect();
        Self { from, to, weights }
    }

    /// The sound at `seconds`, or None if it isn't decoded yet.
    fn sample(&self, track: &Track, seconds: f64) -> Option<[f32; 2]> {
        let at = (seconds * (self.from as usize * Self::STEPS) as f64).round() as usize;
        let first = (at / Self::STEPS) as isize - (Self::TAPS as isize / 2 - 1);
        let mut out = [0.0; 2];
        for (i, weight) in self.weights[at % Self::STEPS].iter().enumerate() {
            let [left, right] = track.frame(first + i as isize)?;
            out[0] += left * weight;
            out[1] += right * weight;
        }
        Some(out)
    }
}

/// Works out what the speakers should do next.
struct Mixer {
    /// Frames per second of the output.
    rate: f64,
    track: Option<Arc<Track>>,
    resampler: Option<Resampler>,
    clicks: Arc<[Click]>,
    next_click: usize,
    /// Seconds per beat, for the metronome on its own.
    beat: Option<f64>,
    beats_per_bar: usize,
    playing: bool,
    metronome: bool,
    /// Seconds into the song.
    position: f64,
    /// Moves between 0 and 1 rather than jumping, as a jump makes a pop.
    volume: f32,
    /// The song is a little quieter under the metronome.
    dip: f32,
    /// Seconds and beats since the metronome started on its own.
    alone: (f64, u32),
    tick: Option<Tick>,
}

impl Default for Mixer {
    fn default() -> Self {
        Self {
            rate: 48_000.0,
            track: None,
            resampler: None,
            clicks: Arc::new([]),
            next_click: 0,
            beat: None,
            beats_per_bar: 1,
            playing: false,
            metronome: false,
            position: 0.0,
            volume: 0.0,
            dip: 1.0,
            alone: (0.0, 0),
            tick: None,
        }
    }
}

struct Tick {
    accent: bool,
    seconds: f32,
}

impl Tick {
    const LENGTH: f32 = 0.08;

    fn sample(&self) -> f32 {
        let (hz, level) = if self.accent {
            (1760.0, 0.4)
        } else {
            (1175.0, 0.3)
        };
        level * (TAU * hz * self.seconds).sin() * (-self.seconds * 60.0).exp()
    }
}

impl Mixer {
    fn is_active(&self) -> bool {
        self.playing || self.metronome || self.volume > 0.0 || self.tick.is_some()
    }

    fn seek(&mut self, seconds: f32) {
        self.position = seconds.max(0.0) as f64;
        self.next_click = self.clicks.partition_point(|c| c.at < seconds);
    }

    /// The next frame, left and right.
    fn next(&mut self) -> [f32; 2] {
        const FADE: f64 = 0.005;
        /// Leaves room for a click on top of the loudest song.
        const UNDER_METRONOME: f32 = 0.6;
        let step = (1.0 / (FADE * self.rate)) as f32;
        let toward = |from: f32, to: f32| from + (to - from).clamp(-step, step);
        self.volume = toward(self.volume, if self.playing { 1.0 } else { 0.0 });
        let dip = if self.metronome { UNDER_METRONOME } else { 1.0 };
        self.dip = toward(self.dip, dip);

        let level = self.volume * self.dip;
        let song = if self.volume > 0.0 {
            self.song().map(|s| s * level)
        } else {
            [0.0; 2]
        };
        if self.playing || !self.metronome {
            self.alone = (0.0, 0);
        } else {
            self.tick_alone();
        }

        let mut click = 0.0;
        if let Some(tick) = &mut self.tick {
            click = tick.sample();
            tick.seconds += (1.0 / self.rate) as f32;
            if tick.seconds > Tick::LENGTH {
                self.tick = None;
            }
        }
        song.map(|s| (s + click).clamp(-1.0, 1.0))
    }

    /// The next frame of the song. Silent, and in the same place, until that's decoded.
    fn song(&mut self) -> [f32; 2] {
        let Some(track) = &self.track else {
            return [0.0; 2];
        };
        let rate = track.rate.load(Ordering::Acquire);
        if rate == 0 {
            return [0.0; 2];
        }
        let ended = |n: &usize| self.position * rate as f64 >= *n as f64;
        if track.length.get().is_some_and(ended) {
            self.playing = false;
            self.volume = 0.0;
            self.seek(0.0);
            return [0.0; 2];
        }
        let resampler = match &mut self.resampler {
            Some(r) if r.from == rate && r.to == self.rate => r,
            other => other.insert(Resampler::new(rate, self.rate)),
        };
        let Some(frame) = resampler.sample(track, self.position) else {
            return [0.0; 2];
        };
        while let Some(click) = self.clicks.get(self.next_click)
            && click.at as f64 <= self.position
        {
            if self.metronome && self.playing {
                self.tick = Some(Tick {
                    accent: click.accent,
                    seconds: 0.0,
                });
            }
            self.next_click += 1;
        }
        self.position += 1.0 / self.rate;
        frame
    }

    fn tick_alone(&mut self) {
        let Some(beat) = self.beat else {
            return;
        };
        let (seconds, count) = &mut self.alone;
        if *seconds >= *count as f64 * beat {
            let bar = self.beats_per_bar.max(1) as u32;
            self.tick = Some(Tick {
                accent: bar > 1 && *count % bar == 0,
                seconds: 0.0,
            });
            *count += 1;
        }
        *seconds += 1.0 / self.rate;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn track(rate: u32, frames: &[[i16; 2]]) -> Arc<Track> {
        let track = Track::new();
        track.rate.store(rate, Ordering::Release);
        for (slot, chunk) in track.chunks.iter().zip(frames.chunks(CHUNK)) {
            slot.set(chunk.to_vec()).unwrap();
        }
        track.length.set(frames.len()).unwrap();
        Arc::new(track)
    }

    fn tone(rate: u32, hz: f32, seconds: f32) -> Vec<[i16; 2]> {
        let value = |i: usize| ((TAU * hz * i as f32 / rate as f32).sin() * 16_000.0) as i16;
        let count = (seconds * rate as f32) as usize;
        (0..count).map(|i| [value(i), -value(i)]).collect()
    }

    fn playing(track: Arc<Track>) -> Mixer {
        Mixer {
            track: Some(track),
            playing: true,
            ..Default::default()
        }
    }

    fn render(mixer: &mut Mixer, seconds: f64) -> Vec<[f32; 2]> {
        let count = (seconds * mixer.rate).round() as usize;
        (0..count).map(|_| mixer.next()).collect()
    }

    /// The times at which a sound starts after silence.
    fn starts(frames: &[[f32; 2]], rate: f64) -> Vec<f64> {
        let mut quiet_for = usize::MAX / 2;
        let mut out = Vec::new();
        for (i, frame) in frames.iter().enumerate() {
            if frame[0].abs() > 0.01 {
                if quiet_for > 1000 {
                    out.push(i as f64 / rate);
                }
                quiet_for = 0;
            } else {
                quiet_for += 1;
            }
        }
        out
    }

    #[test]
    fn converting_the_sample_rate_keeps_the_sound() {
        for (rate, hz) in [(44_100, 440.0), (44_100, 8000.0), (96_000, 5000.0)] {
            let mut mixer = playing(track(rate, &tone(rate, hz, 1.0)));
            let out = render(&mut mixer, 0.9);
            for (i, [left, right]) in out.iter().enumerate().skip(500) {
                let truth = (TAU as f64 * hz as f64 * i as f64 / 48_000.0).sin() as f32
                    * (16_000.0 / 32_768.0);
                assert!(
                    (left - truth).abs() < 0.003 && (right + truth).abs() < 0.003,
                    "{rate} Hz file, {hz} Hz tone, frame {i}: {left} instead of {truth}"
                );
            }
        }
    }

    #[test]
    fn clicks_land_on_the_beats_of_the_song() {
        let mut mixer = playing(track(44_100, &vec![[0; 2]; 44_100 * 3]));
        let at = [0.5, 1.013, 1.49, 2.25];
        let accent = |i| i == 0;
        mixer.clicks = (0..4)
            .map(|i| Click {
                at: at[i],
                accent: accent(i),
            })
            .collect();
        mixer.metronome = true;
        let out = render(&mut mixer, 2.9);
        let found = starts(&out, mixer.rate);
        assert_eq!(found.len(), 4, "{found:?}");
        for (found, at) in found.iter().zip(at) {
            assert!((found - at as f64).abs() < 0.0002, "{found} for {at}");
        }

        // Turned off, or jumped past, they aren't heard.
        mixer.seek(0.2);
        mixer.metronome = false;
        assert!(starts(&render(&mut mixer, 1.0), mixer.rate).is_empty());
        mixer.metronome = true;
        mixer.seek(2.0);
        assert_eq!(starts(&render(&mut mixer, 0.5), mixer.rate).len(), 1);
    }

    #[test]
    fn the_metronome_keeps_time_on_its_own() {
        let mut mixer = Mixer {
            beat: Some(60.0 / 97.0),
            beats_per_bar: 3,
            metronome: true,
            ..Default::default()
        };
        let out = render(&mut mixer, 60.0);
        let found = starts(&out, mixer.rate);
        assert_eq!(found.len(), 97);
        for (i, at) in found.iter().enumerate() {
            assert!((at - i as f64 * 60.0 / 97.0).abs() < 0.0002);
        }
        mixer.metronome = false;
        render(&mut mixer, 0.2);
        assert!(!mixer.is_active());
    }

    #[test]
    fn stopping_keeps_the_place_and_the_end_goes_back_to_the_start() {
        let mut mixer = playing(track(48_000, &tone(48_000, 440.0, 2.0)));
        render(&mut mixer, 1.0);
        mixer.playing = false;
        let out = render(&mut mixer, 0.5);
        assert_eq!(out.last(), Some(&[0.0; 2]));
        assert!((mixer.position - 1.0).abs() < 0.01, "{}", mixer.position);
        assert!(!mixer.is_active());
        mixer.playing = true;
        render(&mut mixer, 1.1);
        assert!(!mixer.playing);
        assert_eq!(mixer.position, 0.0);
    }

    #[test]
    fn waits_for_a_song_that_is_still_being_decoded() {
        let slow = Arc::new(Track::new());
        let mut mixer = playing(slow.clone());
        render(&mut mixer, 0.5);
        assert_eq!(mixer.position, 0.0);
        slow.rate.store(48_000, Ordering::Release);
        slow.chunks[0].set(vec![[8000; 2]; CHUNK]).unwrap();
        render(&mut mixer, 1.0);
        let decoded = CHUNK as f64 / 48_000.0;
        assert!((mixer.position - decoded).abs() < 0.001);
        assert!(mixer.playing);
    }

    #[test]
    fn a_loud_song_and_the_metronome_do_not_distort() {
        let mut mixer = playing(track(48_000, &vec![[32_767; 2]; 48_000]));
        mixer.metronome = true;
        mixer.clicks = Arc::new([Click {
            at: 0.5,
            accent: true,
        }]);
        let peak = render(&mut mixer, 0.9)
            .iter()
            .skip(1000)
            .fold(0f32, |max, f| max.max(f[0].abs()));
        assert!((0.8..1.0).contains(&peak), "{peak}");
    }

    #[test]
    fn decodes_a_file_whole_and_in_stereo() {
        let frames = tone(44_100, 300.0, 3.0);
        let bytes = frames.len() as u32 * 4;
        let mut wav = b"RIFF".to_vec();
        wav.extend((36 + bytes).to_le_bytes());
        wav.extend(b"WAVEfmt \x10\0\0\0\x01\0\x02\0");
        wav.extend(44_100u32.to_le_bytes());
        wav.extend((44_100u32 * 4).to_le_bytes());
        wav.extend(b"\x04\0\x10\0data");
        wav.extend(bytes.to_le_bytes());
        wav.extend(frames.iter().flatten().flat_map(|s| s.to_le_bytes()));
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("song.wav");
        std::fs::write(&path, wav).unwrap();

        let track = Track::decode(path);
        while track.length.get().is_none() {
            assert_eq!(track.error.get(), None);
            thread::sleep(std::time::Duration::from_millis(1));
        }
        assert_eq!(track.length.get(), Some(&frames.len()));
        assert!(frames.len() > 3 * CHUNK);
        for (i, truth) in frames.iter().enumerate() {
            let found = track.frame(i as isize).unwrap();
            for (found, truth) in found.iter().zip(truth) {
                assert!((found * 32_768.0 - *truth as f32).abs() <= 1.0, "frame {i}");
            }
        }
    }

    #[test]
    fn a_missing_file_is_explained() {
        let mut player = Player {
            silent: true,
            ..Default::default()
        };
        player.load(|| Sound {
            path: "/no/such/song.mp3".into(),
            clicks: Arc::new([]),
            bpm: None,
            beats_per_bar: 1,
        });
        player.play(None);
        while player.error().is_none() {
            thread::sleep(std::time::Duration::from_millis(5));
            player.update();
        }
        assert_eq!(player.error(), Some("That file couldn't be opened."));
        assert!(!player.status().playing);
    }

    /// Plays silence on the real speakers.
    #[test]
    #[ignore = "needs a sound output"]
    fn the_real_output_runs_on_time() {
        let mut player = Player::default();
        player.load(|| Sound {
            path: PathBuf::new(),
            clicks: Arc::new([]),
            bpm: None,
            beats_per_bar: 1,
        });
        player.mixer().track = Some(track(44_100, &vec![[0; 2]; 44_100 * 10]));
        player.play(None);
        assert_eq!(player.error(), None);
        thread::sleep(std::time::Duration::from_millis(300));
        let first = player.status().position;
        thread::sleep(std::time::Duration::from_secs(2));
        let moved = player.status().position - first;
        assert!((moved - 2.0).abs() < 0.1, "moved {moved} s in 2 s");
        player.stop();
        thread::sleep(std::time::Duration::from_millis(100));
        player.update();
        assert!(player.output.is_none());
    }
}
