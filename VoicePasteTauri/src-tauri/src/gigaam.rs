//! Built-in GigaAM v3 E2E RNN-T decoder.
//!
//! Derived from `kpoxo6op/gigatype` (MIT License, Copyright (c) 2026
//! Disrupt Builders). The full attribution is in THIRD_PARTY_NOTICES.md.

use std::{
    f32::consts::PI,
    path::{Path, PathBuf},
};

use ort::{session::Session, value::Tensor};
use parking_lot::Mutex;
use rustfft::{num_complex::Complex32, FftPlanner};
use sentencepiece_rust::SentencePieceProcessor;

use crate::transcription_service::TranscriptionService;

const SAMPLE_RATE: u32 = 16_000;
const N_FFT: usize = 320;
const HOP_LENGTH: usize = 160;
const N_MELS: usize = 64;
const ENCODER_WIDTH: usize = 768;
const PREDICTOR_WIDTH: usize = 320;
const MAX_SYMBOLS_PER_FRAME: usize = 3;

pub struct GigaAmService {
    model: Mutex<GigaAm>,
}

impl GigaAmService {
    pub fn load(dir: PathBuf) -> Result<Self, String> {
        Ok(Self {
            model: Mutex::new(GigaAm::load(&dir)?),
        })
    }
}

impl TranscriptionService for GigaAmService {
    fn transcribe(&self, file_path: &Path, _: Option<&str>) -> Result<String, String> {
        self.model.lock().transcribe_file(file_path)
    }
}

struct GigaAm {
    encoder: Session,
    decoder: Session,
    joint: Session,
    tokenizer: SentencePieceProcessor,
}

impl GigaAm {
    fn load(dir: &Path) -> Result<Self, String> {
        let session = |name: &str| {
            Session::builder()
                .map_err(|e| e.to_string())?
                .with_intra_threads(8)
                .map_err(|e| e.to_string())?
                .commit_from_file(dir.join(name))
                .map_err(|e| format!("could not load {name}: {e}"))
        };
        Ok(Self {
            encoder: session("v3_e2e_rnnt_encoder.onnx")?,
            decoder: session("v3_e2e_rnnt_decoder.onnx")?,
            joint: session("v3_e2e_rnnt_joint.onnx")?,
            tokenizer: SentencePieceProcessor::open(dir.join("tokenizer.model"))
                .map_err(|e| format!("could not load tokenizer.model: {e}"))?,
        })
    }

    fn transcribe_file(&mut self, path: &Path) -> Result<String, String> {
        let samples = read_wav(path)?;
        if samples.len() < N_FFT {
            return Err("audio is too short for GigaAM".into());
        }
        let mut parts = Vec::new();
        for chunk in samples.chunks(SAMPLE_RATE as usize * 22) {
            if chunk.len() >= N_FFT {
                let text = self.transcribe_short(chunk)?;
                if !text.trim().is_empty() {
                    parts.push(text);
                }
            }
        }
        Ok(parts.join(" "))
    }

    fn transcribe_short(&mut self, samples: &[f32]) -> Result<String, String> {
        let (features, frames) = log_mel(samples)?;
        let outputs = self.encoder.run(ort::inputs![
            "audio_signal" => Tensor::from_array(([1, N_MELS, frames], features)).map_err(|e| e.to_string())?,
            "length" => Tensor::from_array(([1], vec![frames as i64])).map_err(|e| e.to_string())?,
        ]).map_err(|e| format!("GigaAM encoder failed: {e}"))?;
        let (shape, encoded) = outputs["encoded"]
            .try_extract_tensor::<f32>()
            .map_err(|e| e.to_string())?;
        if shape.len() != 3 || shape[1] as usize != ENCODER_WIDTH {
            return Err(format!("unexpected GigaAM encoder shape: {shape:?}"));
        }
        let frames = shape[2] as usize;
        let encoded = encoded.to_vec();
        let (_, lengths) = outputs["encoded_len"]
            .try_extract_tensor::<i32>()
            .map_err(|e| e.to_string())?;
        let active = lengths.first().copied().unwrap_or_default().max(0) as usize;
        drop(outputs);
        self.decode(&encoded, frames, active)
    }

    fn decode(
        &mut self,
        encoded: &[f32],
        encoded_frames: usize,
        active_frames: usize,
    ) -> Result<String, String> {
        let blank = self.tokenizer.piece_size() as i64;
        let (mut tokens, mut last, mut hidden, mut cell, mut has_state) = (
            Vec::new(),
            blank,
            vec![0.0; PREDICTOR_WIDTH],
            vec![0.0; PREDICTOR_WIDTH],
            false,
        );
        for frame in 0..active_frames.min(encoded_frames) {
            for _ in 0..MAX_SYMBOLS_PER_FRAME {
                let label = if has_state { last } else { blank };
                let out = self.decoder.run(ort::inputs![
                    "x" => Tensor::from_array(([1, 1], vec![label])).map_err(|e| e.to_string())?,
                    "h.1" => Tensor::from_array(([1, 1, PREDICTOR_WIDTH], hidden.clone())).map_err(|e| e.to_string())?,
                    "c.1" => Tensor::from_array(([1, 1, PREDICTOR_WIDTH], cell.clone())).map_err(|e| e.to_string())?,
                ]).map_err(|e| format!("GigaAM predictor failed: {e}"))?;
                let (_, prediction) = out["dec"]
                    .try_extract_tensor::<f32>()
                    .map_err(|e| e.to_string())?;
                let (_, next_hidden) = out["h"]
                    .try_extract_tensor::<f32>()
                    .map_err(|e| e.to_string())?;
                let (_, next_cell) = out["c"]
                    .try_extract_tensor::<f32>()
                    .map_err(|e| e.to_string())?;
                let (prediction, next_hidden, next_cell) = (
                    prediction.to_vec(),
                    next_hidden.to_vec(),
                    next_cell.to_vec(),
                );
                drop(out);
                let enc = (0..ENCODER_WIDTH)
                    .map(|channel| encoded[channel * encoded_frames + frame])
                    .collect::<Vec<_>>();
                let out = self.joint.run(ort::inputs![
                    "enc" => Tensor::from_array(([1, ENCODER_WIDTH, 1], enc)).map_err(|e| e.to_string())?,
                    "dec" => Tensor::from_array(([1, PREDICTOR_WIDTH, 1], prediction)).map_err(|e| e.to_string())?,
                ]).map_err(|e| format!("GigaAM joint network failed: {e}"))?;
                let (_, logits) = out["joint"]
                    .try_extract_tensor::<f32>()
                    .map_err(|e| e.to_string())?;
                let token = logits
                    .iter()
                    .enumerate()
                    .max_by(|(_, a), (_, b)| a.total_cmp(b))
                    .map(|(index, _)| index as i64)
                    .ok_or("GigaAM joint network returned no logits")?;
                drop(out);
                if token == blank {
                    break;
                }
                tokens.push(token as i32);
                last = token;
                hidden = next_hidden;
                cell = next_cell;
                has_state = true;
            }
        }
        self.tokenizer
            .decode(&tokens)
            .map_err(|e| format!("could not decode GigaAM tokens: {e}"))
    }
}

fn read_wav(path: &Path) -> Result<Vec<f32>, String> {
    let mut reader = hound::WavReader::open(path)
        .map_err(|e| format!("could not read {}: {e}", path.display()))?;
    let spec = reader.spec();
    let channels = spec.channels.max(1) as usize;
    let samples = match (spec.sample_format, spec.bits_per_sample) {
        (hound::SampleFormat::Int, 16) => reader
            .samples::<i16>()
            .map(|x| x.map(|v| v as f32 / 32768.0))
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())?,
        (hound::SampleFormat::Float, 32) => reader
            .samples::<f32>()
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())?,
        _ => return Err("audio must be 16-bit PCM or 32-bit float WAV".into()),
    };
    let mono = samples
        .chunks_exact(channels)
        .map(|frame| frame.iter().sum::<f32>() / channels as f32)
        .collect::<Vec<_>>();
    Ok(resample_linear(&mono, spec.sample_rate, SAMPLE_RATE))
}

fn resample_linear(samples: &[f32], from: u32, to: u32) -> Vec<f32> {
    if from == to || samples.is_empty() {
        return samples.to_vec();
    }
    let output_len = ((samples.len() as u64 * to as u64) / from as u64) as usize;
    (0..output_len)
        .map(|i| {
            let position = i as f64 * from as f64 / to as f64;
            let left = position as usize;
            let right = (left + 1).min(samples.len() - 1);
            samples[left] + (samples[right] - samples[left]) * (position as f32 - left as f32)
        })
        .collect()
}

fn log_mel(samples: &[f32]) -> Result<(Vec<f32>, usize), String> {
    if samples.len() < N_FFT {
        return Err("audio is too short for GigaAM".into());
    }
    let frames = (samples.len() - N_FFT) / HOP_LENGTH + 1;
    let frequencies = (0..=N_FFT / 2)
        .map(|i| i as f32 * SAMPLE_RATE as f32 / N_FFT as f32)
        .collect::<Vec<_>>();
    let hz_to_mel = |hz: f32| 2595.0 * (1.0 + hz / 700.0).log10();
    let mel_to_hz = |mel: f32| 700.0 * (10_f32.powf(mel / 2595.0) - 1.0);
    let max_mel = hz_to_mel(SAMPLE_RATE as f32 / 2.0);
    let points = (0..N_MELS + 2)
        .map(|i| mel_to_hz(max_mel * i as f32 / (N_MELS + 1) as f32))
        .collect::<Vec<_>>();
    let mut filters = vec![0.0; frequencies.len() * N_MELS];
    for (frequency, value) in frequencies.iter().enumerate() {
        for mel in 0..N_MELS {
            let lower = (*value - points[mel]) / (points[mel + 1] - points[mel]);
            let upper = (points[mel + 2] - *value) / (points[mel + 2] - points[mel + 1]);
            filters[frequency * N_MELS + mel] = lower.min(upper).max(0.0);
        }
    }
    let window = (0..N_FFT)
        .map(|i| 0.5 - 0.5 * (2.0 * PI * i as f32 / N_FFT as f32).cos())
        .collect::<Vec<_>>();
    let fft = FftPlanner::<f32>::new().plan_fft_forward(N_FFT);
    let mut spectrum = vec![Complex32::new(0.0, 0.0); N_FFT];
    let mut features = vec![0.0; N_MELS * frames];
    for frame in 0..frames {
        let offset = frame * HOP_LENGTH;
        for i in 0..N_FFT {
            spectrum[i] = Complex32::new(samples[offset + i] * window[i], 0.0);
        }
        fft.process(&mut spectrum);
        for mel in 0..N_MELS {
            let power = spectrum[..=N_FFT / 2]
                .iter()
                .enumerate()
                .map(|(f, v)| v.norm_sqr() * filters[f * N_MELS + mel])
                .sum::<f32>();
            features[mel * frames + frame] = power.clamp(1e-9, 1e9).ln();
        }
    }
    Ok((features, frames))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Runs only when a real GigaAM model and WAV are supplied by a developer.
    #[test]
    #[ignore = "requires GIGAAM_TEST_WAV and the downloaded GigaAM model"]
    fn transcribes_real_wav() {
        let wav = std::env::var("GIGAAM_TEST_WAV").expect("set GIGAAM_TEST_WAV");
        let dir = crate::local_transcriber::find_gigaam_model_dir().expect("download GigaAM first");
        let service = GigaAmService::load(dir).expect("load GigaAM");
        let text = service
            .transcribe(Path::new(&wav), Some("ru"))
            .expect("transcribe WAV");
        assert!(
            !text.trim().is_empty(),
            "GigaAM returned an empty transcript"
        );
        println!("GigaAM transcript: {text}");
    }
}
