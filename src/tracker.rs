//! Finds beats and downbeats with the "Beat This!" neural network, which is embedded in the binary.

use std::collections::HashMap;
use std::sync::Arc;

use anyhow::{Result, anyhow, ensure};
use beat_this::{BeatAnalysis, BeatThis, Tensor};
use rten::{NodeId, ValueView};
use rten_tensor::Layout;

use crate::audio::Audio;
use crate::progress::Progress;
use crate::rhythm::Spectrogram;

static MEL_MODEL: &[u8] = include_bytes!("../assets/mel_spectrogram.onnx");
static BEAT_MODEL: &[u8] = include_bytes!("../assets/beat_this.onnx");

/// Spectrogram frames per second.
const FPS: f32 = 50.0;
/// The network sees 30 s at a time and drops 6 frames at each edge.
const CHUNK_FRAMES: f32 = 1500.0 - 2.0 * 6.0;

/// An embedded network that reports progress and stops when the user cancels.
struct Network {
    model: rten::Model,
    progress: Arc<Progress>,
    /// Expected number of runs, for stages worth showing a progress bar for.
    expected_runs: Option<f32>,
    runs: f32,
}

impl Network {
    fn load(bytes: &'static [u8], progress: Arc<Progress>, runs: Option<f32>) -> Result<Self> {
        let model = rten::Model::load_static_slice(bytes)?;
        Ok(Self {
            model,
            progress,
            expected_runs: runs,
            runs: 0.0,
        })
    }

    fn name(&self, id: NodeId) -> String {
        self.model
            .node_info(id)
            .and_then(|info| info.name().map(str::to_owned))
            .unwrap_or_default()
    }
}

impl beat_this::Model for Network {
    fn run(&mut self, inputs: &[(&str, &Tensor)]) -> Result<HashMap<String, Tensor>> {
        self.progress.check()?;
        if let Some(expected) = self.expected_runs {
            let fraction = (self.runs / expected).min(1.0);
            self.progress.set("Listening for the beat", Some(fraction));
        }
        self.runs += 1.0;

        let inputs = inputs
            .iter()
            .map(|(name, t)| {
                let id = self.model.node_id(name)?;
                let view = ValueView::from_shape(t.shape.as_slice(), t.data.as_slice())
                    .map_err(|e| anyhow!("bad input {name}: {e}"))?;
                Ok((id, view.into()))
            })
            .collect::<Result<Vec<_>>>()?;
        let ids = self.model.output_ids().to_vec();
        let outputs = self.model.run(inputs, &ids, None)?;
        ids.iter()
            .zip(outputs)
            .map(|(&id, value)| {
                let tensor = value
                    .into_tensor::<f32>()
                    .ok_or_else(|| anyhow!("network output isn't f32"))?;
                let shape = tensor.shape().to_vec();
                Ok((
                    self.name(id),
                    Tensor {
                        shape,
                        data: tensor.into_data(),
                    },
                ))
            })
            .collect()
    }
}

pub fn track(audio: &Audio, progress: &Arc<Progress>) -> Result<BeatAnalysis> {
    ensure!(
        audio.seconds() >= 3.0,
        "That clip is too short to analyse. Try at least 10 seconds."
    );
    let runs = (audio.seconds() * FPS / CHUNK_FRAMES).ceil();
    let mel = Network::load(MEL_MODEL, progress.clone(), None)?;
    let beat = Network::load(BEAT_MODEL, progress.clone(), Some(runs))?;
    BeatThis::from_models(mel, beat).analyze_audio(&audio.samples, audio.rate)
}

pub fn spectrogram(tracked: &BeatAnalysis) -> Spectrogram<'_> {
    Spectrogram {
        data: &tracked.mel.data,
        bands: tracked.mel.shape[2],
        fps: FPS,
    }
}
