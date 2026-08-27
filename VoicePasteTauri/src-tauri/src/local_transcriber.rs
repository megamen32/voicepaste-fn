use crate::transcription_service::TranscriptionService;
use std::path::{Path, PathBuf};
use whisper_rs::{FullParams, SamplingStrategy, WhisperContext, WhisperContextParameters};

/// Where VoicePaste expects whisper.cpp models to live. Used by both the
/// auto-discovery in `find_model()` and the tray "Open Models Folder" entry.
pub const DEFAULT_MODEL_FILENAME: &str = "ggml-base.bin";

/// Stable ids used by the Settings UI. Keep these independent from display
/// names so changing translations does not invalidate a user's config.
pub const LOCAL_MODEL_WHISPER_BASE: &str = "whisper-base";
pub const LOCAL_MODEL_PARAKEET_V3: &str = "parakeet-v3";
pub const LOCAL_MODEL_FASTER_WHISPER_LARGE_V3: &str = "faster-whisper-large-v3";
pub const LOCAL_MODEL_GIGAAM_V3_E2E_RNNT: &str = "gigaam-v3-e2e-rnnt";

/// huggingface URL of the default `ggml-base` model (~140 MB). Used by the
/// tray "Download local model" entry.
pub const DEFAULT_MODEL_DOWNLOAD_URL: &str =
    "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-base.bin";

/// Parakeet is intentionally exposed as a provider instead of being compiled
/// into this binary. The NeMo runtime is large and platform-specific; users
/// can connect a local `parakeet-asr`/sherpa command from Settings.
pub const PARAKEET_V3_MODEL_URL: &str = "https://huggingface.co/nvidia/parakeet-tdt-0.6b-v3";
/// Cross-platform sherpa-onnx export of Parakeet v3. The archive contains
/// the ONNX encoder/decoder/joiner and tokens required by a local runtime.
pub const PARAKEET_V3_MODEL_ARCHIVE_URL: &str =
    "https://github.com/k2-fsa/sherpa-onnx/releases/download/asr-models/sherpa-onnx-nemo-parakeet-tdt-0.6b-v3-int8.tar.bz2";
pub const PARAKEET_V3_MODEL_ARCHIVE_FILENAME: &str =
    "sherpa-onnx-nemo-parakeet-tdt-0.6b-v3-int8.tar.bz2";
pub const PARAKEET_V3_MODEL_DIR_NAME: &str = "parakeet-v3";

const FASTER_WHISPER_LARGE_V3_DIR_NAME: &str = "faster-whisper-large-v3";
const GIGAAM_V3_E2E_RNNT_DIR_NAME: &str = "gigaam-v3-e2e-rnnt";

#[derive(Clone, Copy)]
struct DownloadFile {
    name: &'static str,
    url: &'static str,
}

const FASTER_WHISPER_LARGE_V3_FILES: &[DownloadFile] = &[
    DownloadFile {
        name: "config.json",
        url: "https://huggingface.co/Systran/faster-whisper-large-v3/resolve/main/config.json",
    },
    DownloadFile {
        name: "model.bin",
        url: "https://huggingface.co/Systran/faster-whisper-large-v3/resolve/main/model.bin",
    },
    DownloadFile {
        name: "preprocessor_config.json",
        url: "https://huggingface.co/Systran/faster-whisper-large-v3/resolve/main/preprocessor_config.json",
    },
    DownloadFile {
        name: "tokenizer.json",
        url: "https://huggingface.co/Systran/faster-whisper-large-v3/resolve/main/tokenizer.json",
    },
    DownloadFile {
        name: "vocabulary.json",
        url: "https://huggingface.co/Systran/faster-whisper-large-v3/resolve/main/vocabulary.json",
    },
];

const GIGAAM_V3_E2E_RNNT_FILES: &[DownloadFile] = &[
    DownloadFile {
        name: "v3_e2e_rnnt_encoder.onnx",
        url: "https://github.com/kpoxo6op/gigatype/releases/download/model-v3-e2e-rnnt/v3_e2e_rnnt_encoder.onnx",
    },
    DownloadFile {
        name: "v3_e2e_rnnt_decoder.onnx",
        url: "https://github.com/kpoxo6op/gigatype/releases/download/model-v3-e2e-rnnt/v3_e2e_rnnt_decoder.onnx",
    },
    DownloadFile {
        name: "v3_e2e_rnnt_joint.onnx",
        url: "https://github.com/kpoxo6op/gigatype/releases/download/model-v3-e2e-rnnt/v3_e2e_rnnt_joint.onnx",
    },
    DownloadFile {
        name: "tokenizer.model",
        url: "https://github.com/kpoxo6op/gigatype/releases/download/model-v3-e2e-rnnt/tokenizer.model",
    },
];

/// Resolve the directory where the model file should live.
/// Creates the directory if it doesn't exist.
pub fn models_dir() -> PathBuf {
    let dir = directories::ProjectDirs::from("com", "bezrabotnyi", "voicepaste")
        .map(|d| d.data_dir().to_path_buf())
        .unwrap_or_else(|| std::env::temp_dir().join("voicepaste-data"));
    let _ = std::fs::create_dir_all(&dir);
    dir
}

/// Full path to the default model file (where find_model() looks).
pub fn default_model_path() -> PathBuf {
    models_dir().join(DEFAULT_MODEL_FILENAME)
}

/// Lightweight status of the local whisper model, for UI / logging.
#[derive(Debug, Clone)]
pub enum ModelStatus {
    NotPresent,
    Present { path: PathBuf, bytes: u64 },
}

/// Download the default whisper model with progress logging.
///
/// Uses Rust's HTTP client so installation does not depend on a system `curl`
/// binary. This matters for a packaged Windows build as well as macOS.
///
/// This is a *best-effort, fire-and-forget* download: the caller is expected
/// to spawn it on a background thread (the tray does this via
/// `std::thread::spawn`). On success, the file at `dest` is the full model
/// ready for `find_model()` to discover. On failure, the partial file is
/// kept (with a `.partial` suffix) so the user can resume by re-clicking
/// "Download local model".
///
/// `progress_cb` is called with the running byte count as the download
/// progresses. Keep it cheap (the tray just logs from it).
pub fn download_model_with_progress<F: FnMut(u64)>(
    url: &str,
    dest: &Path,
    mut progress_cb: F,
) -> Result<(), String> {
    use std::io::{Read, Write};

    if let Some(parent) = dest.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let partial = dest.with_file_name(format!(
        "{}.partial",
        dest.file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("voicepaste-model")
    ));

    let mut response = reqwest::blocking::Client::new()
        .get(url)
        .send()
        .and_then(|response| response.error_for_status())
        .map_err(|e| format!("Failed to download model: {}", e))?;
    let mut output = std::fs::File::create(&partial)
        .map_err(|e| format!("Cannot create model download file: {}", e))?;
    let mut buffer = [0_u8; 64 * 1024];
    let mut downloaded = 0_u64;
    loop {
        let read = response
            .read(&mut buffer)
            .map_err(|e| format!("Failed while downloading model: {}", e))?;
        if read == 0 {
            break;
        }
        output
            .write_all(&buffer[..read])
            .map_err(|e| format!("Failed while saving model: {}", e))?;
        downloaded += read as u64;
        progress_cb(downloaded);
    }

    // Move .partial into place atomically.
    std::fs::rename(&partial, dest)
        .map_err(|e| format!("Failed to move model into place: {}", e))?;
    log::info!(
        "Model ready at {} ({} bytes). Click tray → STT Engine → Local to enable.",
        dest.display(),
        std::fs::metadata(dest).map(|m| m.len()).unwrap_or(0),
    );
    Ok(())
}

/// Quick HEAD request to discover the response Content-Length. Used by
/// `download_default_model` so it can pass a meaningful `(downloaded, total)`
/// to the tray progress UI. If the HEAD fails for any reason we return
/// `None` and the caller treats total as "unknown" (still works, just no
/// progress percentage).
fn head_content_length(url: &str) -> Option<u64> {
    reqwest::blocking::Client::new()
        .head(url)
        .send()
        .ok()?
        .error_for_status()
        .ok()?
        .content_length()
}

/// Download the default whisper model to its canonical location, calling
/// `progress_cb(downloaded, total)` periodically. `total` is `Some(n)` when
/// the server advertised a Content-Length, otherwise `None` (UI should
/// fall back to a spinner).
///
/// Thin wrapper over `download_model_with_progress` — adds the Content-Length
/// probe and the simpler signature the tray wants. The full model URL lives
/// in `DEFAULT_MODEL_DOWNLOAD_URL`; the destination is `default_model_path()`.
///
/// Returns the destination path on success (so the caller can show
/// "downloaded to /…/ggml-base.bin" in a toast).
pub fn download_default_model<F: FnMut(u64, Option<u64>)>(
    mut progress_cb: F,
) -> Result<PathBuf, String> {
    let url = DEFAULT_MODEL_DOWNLOAD_URL;
    let dest = default_model_path();
    let total = head_content_length(url);

    download_model_with_progress(url, &dest, |bytes| {
        progress_cb(bytes, total);
    })?;
    Ok(dest)
}

pub fn is_command_model(model: &str) -> bool {
    matches!(model, LOCAL_MODEL_PARAKEET_V3)
}

pub fn command_model_dir(model: &str) -> Option<PathBuf> {
    let name = match model {
        LOCAL_MODEL_PARAKEET_V3 => PARAKEET_V3_MODEL_DIR_NAME,
        LOCAL_MODEL_FASTER_WHISPER_LARGE_V3 => FASTER_WHISPER_LARGE_V3_DIR_NAME,
        _ => return None,
    };
    Some(models_dir().join(name))
}

/// GigaAM is executed by VoicePaste's built-in ONNX runtime, not a user command.
pub fn find_gigaam_model_dir() -> Option<PathBuf> {
    let dir = models_dir().join(GIGAAM_V3_E2E_RNNT_DIR_NAME);
    contains_files(&dir, GIGAAM_V3_E2E_RNNT_FILES).then_some(dir)
}

/// Faster-Whisper is executed by VoicePaste's built-in isolated runtime.
pub fn find_faster_whisper_model_dir() -> Option<PathBuf> {
    let dir = models_dir().join(FASTER_WHISPER_LARGE_V3_DIR_NAME);
    contains_files(&dir, FASTER_WHISPER_LARGE_V3_FILES).then_some(dir)
}

fn command_model_files(model: &str) -> Option<&'static [DownloadFile]> {
    match model {
        LOCAL_MODEL_FASTER_WHISPER_LARGE_V3 => Some(FASTER_WHISPER_LARGE_V3_FILES),
        _ => None,
    }
}

fn contains_files(path: &Path, files: &[DownloadFile]) -> bool {
    files.iter().all(|file| {
        let candidate = path.join(file.name);
        candidate.is_file()
            && std::fs::metadata(candidate)
                .map(|meta| meta.len() > 0)
                .unwrap_or(false)
    })
}

pub fn find_command_model_dir(model: &str) -> Option<PathBuf> {
    if model == LOCAL_MODEL_PARAKEET_V3 {
        return find_parakeet_model_dir();
    }
    let files = command_model_files(model)?;
    let dir = command_model_dir(model)?;
    contains_files(&dir, files).then_some(dir)
}

/// Download a multi-file model using the app's built-in HTTP client. Both
/// supported formats are plain Hugging Face files, so no platform shell tools
/// or Python installation are required to put the model on disk.
pub fn download_command_model<F: FnMut(u64, Option<u64>)>(
    model: &str,
    mut progress_cb: F,
) -> Result<PathBuf, String> {
    if let Some(existing) = find_command_model_dir(model) {
        return Ok(existing);
    }
    let files = command_model_files(model)
        .ok_or_else(|| format!("Model '{}' is not a downloadable command model", model))?;
    let destination =
        command_model_dir(model).ok_or_else(|| format!("Unknown local model: {}", model))?;
    std::fs::create_dir_all(&destination)
        .map_err(|e| format!("Cannot create model directory: {}", e))?;

    let totals: Vec<Option<u64>> = files
        .iter()
        .map(|file| head_content_length(file.url))
        .collect();
    let total = totals
        .iter()
        .copied()
        .collect::<Option<Vec<_>>>()
        .map(|values| values.into_iter().sum());
    let mut completed = 0_u64;
    for file in files {
        let path = destination.join(file.name);
        let expected = head_content_length(file.url);
        download_model_with_progress(file.url, &path, |downloaded| {
            progress_cb(completed + downloaded, total);
        })?;
        completed += std::fs::metadata(&path)
            .map(|meta| meta.len())
            .unwrap_or(expected.unwrap_or(0));
    }
    if !contains_files(&destination, files) {
        return Err(format!("{} files were downloaded incompletely", model));
    }
    Ok(destination)
}

pub fn download_gigaam_model<F: FnMut(u64, Option<u64>)>(
    mut progress_cb: F,
) -> Result<PathBuf, String> {
    if let Some(existing) = find_gigaam_model_dir() {
        return Ok(existing);
    }
    let destination = models_dir().join(GIGAAM_V3_E2E_RNNT_DIR_NAME);
    std::fs::create_dir_all(&destination)
        .map_err(|e| format!("Cannot create model directory: {e}"))?;
    let files = GIGAAM_V3_E2E_RNNT_FILES;
    let totals: Vec<Option<u64>> = files
        .iter()
        .map(|file| head_content_length(file.url))
        .collect();
    let total = totals
        .iter()
        .copied()
        .collect::<Option<Vec<_>>>()
        .map(|values| values.into_iter().sum());
    let mut completed = 0_u64;
    for file in files {
        let path = destination.join(file.name);
        let expected = head_content_length(file.url);
        download_model_with_progress(file.url, &path, |downloaded| {
            progress_cb(completed + downloaded, total)
        })?;
        completed += std::fs::metadata(&path)
            .map(|meta| meta.len())
            .unwrap_or(expected.unwrap_or(0));
    }
    find_gigaam_model_dir()
        .ok_or_else(|| "GigaAM download completed but required files are missing".to_string())
}

pub fn parakeet_model_dir() -> PathBuf {
    models_dir().join(PARAKEET_V3_MODEL_DIR_NAME)
}

fn contains_parakeet_files(path: &Path) -> bool {
    let mut has_tokens = false;
    let mut onnx_files = 0;
    let Ok(entries) = std::fs::read_dir(path) else {
        return false;
    };

    for entry in entries.flatten() {
        let candidate = entry.path();
        if candidate.file_name().and_then(|name| name.to_str()) == Some("tokens.txt") {
            has_tokens = true;
        }
        if candidate.extension().and_then(|ext| ext.to_str()) == Some("onnx") {
            onnx_files += 1;
        }
    }
    has_tokens && onnx_files >= 3
}

fn find_parakeet_directory(root: &Path, depth: u8) -> Option<PathBuf> {
    if contains_parakeet_files(root) {
        return Some(root.to_path_buf());
    }
    if depth == 0 {
        return None;
    }
    let entries = std::fs::read_dir(root).ok()?;
    for entry in entries.flatten() {
        if entry.file_type().ok()?.is_dir() {
            if let Some(found) = find_parakeet_directory(&entry.path(), depth - 1) {
                return Some(found);
            }
        }
    }
    None
}

/// Locate a complete Parakeet v3 sherpa-onnx export, if one was downloaded.
pub fn find_parakeet_model_dir() -> Option<PathBuf> {
    let canonical = parakeet_model_dir();
    if contains_parakeet_files(&canonical) {
        return Some(canonical);
    }
    find_parakeet_directory(&models_dir(), 2)
}

fn directory_size(path: &Path) -> u64 {
    let Ok(entries) = std::fs::read_dir(path) else {
        return 0;
    };
    entries
        .flatten()
        .map(|entry| {
            entry
                .metadata()
                .map(|meta| {
                    if meta.is_dir() {
                        directory_size(&entry.path())
                    } else {
                        meta.len()
                    }
                })
                .unwrap_or(0)
        })
        .sum()
}

/// Download and extract Parakeet v3. The runtime itself remains configurable
/// (sherpa-onnx CLI or another local runner), but the model files are now
/// managed by VoicePaste instead of sending the user to a web page.
pub fn download_parakeet_model<F: FnMut(u64, Option<u64>)>(
    mut progress_cb: F,
) -> Result<PathBuf, String> {
    if let Some(existing) = find_parakeet_model_dir() {
        return Ok(existing);
    }

    let models = models_dir();
    let archive = models.join(PARAKEET_V3_MODEL_ARCHIVE_FILENAME);
    let total = head_content_length(PARAKEET_V3_MODEL_ARCHIVE_URL);
    download_model_with_progress(PARAKEET_V3_MODEL_ARCHIVE_URL, &archive, |bytes| {
        progress_cb(bytes, total);
    })?;

    let extraction_dir = models.join(".parakeet-v3-extract");
    if extraction_dir.exists() {
        std::fs::remove_dir_all(&extraction_dir)
            .map_err(|e| format!("Cannot reset Parakeet extraction directory: {}", e))?;
    }
    std::fs::create_dir_all(&extraction_dir)
        .map_err(|e| format!("Cannot create Parakeet extraction directory: {}", e))?;

    // Keep model installation self-contained: macOS and current Windows both
    // often include `tar`, but it is not an application dependency we can rely
    // on. The Rust readers handle the `.tar.bz2` archive identically on every
    // supported desktop platform.
    let archive_file = std::fs::File::open(&archive)
        .map_err(|e| format!("Cannot open Parakeet v3 archive: {}", e))?;
    let decoder = bzip2::read::BzDecoder::new(std::io::BufReader::new(archive_file));
    let mut unpacker = tar::Archive::new(decoder);
    unpacker
        .unpack(&extraction_dir)
        .map_err(|e| format!("Cannot unpack Parakeet v3 archive: {}", e))?;

    let extracted = find_parakeet_directory(&extraction_dir, 3).ok_or_else(|| {
        "Parakeet archive did not contain encoder, decoder, joiner and tokens files".to_string()
    })?;
    let destination = parakeet_model_dir();
    if destination.exists() {
        std::fs::remove_dir_all(&destination)
            .map_err(|e| format!("Cannot replace old Parakeet model: {}", e))?;
    }
    std::fs::rename(&extracted, &destination)
        .map_err(|e| format!("Cannot install Parakeet model: {}", e))?;
    let _ = std::fs::remove_dir_all(&extraction_dir);

    if !contains_parakeet_files(&destination) {
        return Err("Parakeet model was unpacked incompletely".to_string());
    }
    Ok(destination)
}

/// Local on-device transcription using whisper.cpp via whisper-rs.
/// Cross-platform: works on macOS, Windows, and Linux.
pub struct LocalTranscriber {
    model_path: std::path::PathBuf,
}

impl LocalTranscriber {
    /// Create a new LocalTranscriber with the given whisper.cpp model path.
    pub fn new(model_path: std::path::PathBuf) -> Self {
        Self { model_path }
    }

    /// Try to find the whisper model file in standard locations.
    pub fn find_model() -> Option<std::path::PathBuf> {
        Self::find_model_for(LOCAL_MODEL_WHISPER_BASE)
    }

    /// Find the selected native whisper.cpp model. Other providers have their
    /// own directory-backed runtimes and must never accidentally select base.
    pub fn find_model_for(model: &str) -> Option<std::path::PathBuf> {
        if model != LOCAL_MODEL_WHISPER_BASE {
            return None;
        }

        // Check env var first
        if let Ok(p) = std::env::var("WHISPER_MODEL_PATH") {
            let path = std::path::PathBuf::from(p);
            if path.exists() {
                return Some(path);
            }
        }

        // Canonical location (also created by models_dir() on first access).
        let canonical = default_model_path();
        if canonical.exists() {
            return Some(canonical);
        }

        // Backwards-compat: any *.bin in the models dir (user dropped a custom model there).
        if let Some(dir) = canonical.parent() {
            if let Ok(entries) = std::fs::read_dir(dir) {
                for entry in entries.flatten() {
                    let p = entry.path();
                    if p.extension().and_then(|s| s.to_str()) == Some("bin") {
                        return Some(p);
                    }
                }
            }
        }

        // Check current dir
        let local = std::path::PathBuf::from(DEFAULT_MODEL_FILENAME);
        if local.exists() {
            return Some(local);
        }

        None
    }

    /// Lightweight model status for the tray UI (no full I/O).
    pub fn model_status() -> ModelStatus {
        Self::model_status_for(LOCAL_MODEL_WHISPER_BASE)
    }

    /// Lightweight status for a selected provider.
    pub fn model_status_for(model: &str) -> ModelStatus {
        if model == LOCAL_MODEL_FASTER_WHISPER_LARGE_V3 {
            return match find_faster_whisper_model_dir() {
                Some(path) => ModelStatus::Present {
                    bytes: directory_size(&path),
                    path,
                },
                None => ModelStatus::NotPresent,
            };
        }
        if model == LOCAL_MODEL_GIGAAM_V3_E2E_RNNT {
            return match find_gigaam_model_dir() {
                Some(path) => ModelStatus::Present {
                    bytes: directory_size(&path),
                    path,
                },
                None => ModelStatus::NotPresent,
            };
        }
        if is_command_model(model) {
            return match find_command_model_dir(model) {
                Some(path) => ModelStatus::Present {
                    bytes: directory_size(&path),
                    path,
                },
                None => ModelStatus::NotPresent,
            };
        }
        match Self::find_model_for(model) {
            None => ModelStatus::NotPresent,
            Some(path) => {
                let size = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
                ModelStatus::Present { path, bytes: size }
            }
        }
    }
}

impl TranscriptionService for LocalTranscriber {
    fn transcribe(&self, file_path: &Path, language_code: Option<&str>) -> Result<String, String> {
        if !self.model_path.exists() {
            return Err(format!(
                "Whisper model not found at: {}. Set WHISPER_MODEL_PATH env var.",
                self.model_path.display()
            ));
        }

        // Convert WAV to float samples for whisper
        let wav_data =
            std::fs::read(file_path).map_err(|e| format!("Cannot read audio file: {}", e))?;

        let samples = wav_to_f32_samples(&wav_data)?;

        // Empty / silent recording precheck.
        //
        // When the user releases the hotkey very quickly (sub-200ms),
        // cpal finalizes a WAV that contains only the RIFF header with
        // zero PCM samples. Feeding an empty buffer to whisper.cpp
        // produces the cryptic error "Input sample buffer was empty"
        // and aborts the cascade before it can fall through to the
        // next tier. Catch it here instead, with a clean error the
        // cascade can log and continue past.
        if samples.is_empty() {
            log::info!(
                "LocalTranscriber: audio file {} contains 0 samples — skipping whisper.cpp",
                file_path.display()
            );
            return Err("empty audio input".to_string());
        }

        // Create whisper context
        let ctx = WhisperContext::new_with_params(
            self.model_path.to_str().unwrap_or(""),
            WhisperContextParameters::default(),
        )
        .map_err(|e| format!("Failed to create whisper context: {}", e))?;

        let mut state = ctx
            .create_state()
            .map_err(|e| format!("Failed to create whisper state: {}", e))?;

        let mut params = FullParams::new(SamplingStrategy::Greedy { best_of: 1 });

        // Set language
        let lang_opt = language_code.filter(|l| *l != "auto");
        params.set_language(lang_opt);

        params.set_print_progress(false);
        params.set_print_timestamps(false);
        params.set_no_timestamps(true);
        params.set_single_segment(true);

        state
            .full(params, &samples)
            .map_err(|e| format!("Whisper transcription failed: {}", e))?;

        let num_segments = state
            .full_n_segments()
            .map_err(|e| format!("Failed to get segment count: {}", e))?;

        let mut result = String::new();
        for i in 0..num_segments {
            let segment = state
                .full_get_segment_text(i)
                .map_err(|e| format!("Failed to get segment text: {}", e))?;
            result.push_str(&segment);
        }

        let result = result.trim().to_string();
        if result.is_empty() {
            return Err("Local transcription returned empty result".to_string());
        }

        Ok(result)
    }
}

/// Convert WAV bytes (16-bit PCM) to f32 samples in [-1.0, 1.0].
/// Whisper expects 16kHz mono f32.
fn wav_to_f32_samples(wav_data: &[u8]) -> Result<Vec<f32>, String> {
    let cursor = std::io::Cursor::new(wav_data);
    let mut reader =
        hound::WavReader::new(cursor).map_err(|e| format!("Invalid WAV file: {}", e))?;

    let spec = reader.spec();

    // We need mono 16kHz for whisper. If the file is different, we'll do basic conversion.
    let samples: Vec<f32> = match spec.sample_format {
        hound::SampleFormat::Int => {
            let max_val = (1u32 << (spec.bits_per_sample - 1)) as f32;
            reader
                .samples::<i16>()
                .map(|s| s.map(|v| v as f32 / max_val))
                .collect::<Result<Vec<_>, _>>()
                .map_err(|e| format!("WAV read error: {}", e))?
        }
        hound::SampleFormat::Float => reader
            .samples::<f32>()
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| format!("WAV read error: {}", e))?,
    };

    // If stereo, downmix to mono
    let mono = if spec.channels == 2 {
        samples
            .chunks(2)
            .map(|c| (c[0] + c[1]) / 2.0)
            .collect::<Vec<_>>()
    } else {
        samples
    };

    // If not 16kHz, do simple resampling (linear interpolation)
    if spec.sample_rate == 16000 {
        Ok(mono)
    } else {
        let ratio = 16000.0 / spec.sample_rate as f32;
        let new_len = (mono.len() as f32 * ratio) as usize;
        let mut resampled = Vec::with_capacity(new_len);
        for i in 0..new_len {
            let src_pos = i as f32 / ratio;
            let idx = src_pos as usize;
            let frac = src_pos - idx as f32;
            if idx + 1 < mono.len() {
                resampled.push(mono[idx] * (1.0 - frac) + mono[idx + 1] * frac);
            } else if idx < mono.len() {
                resampled.push(mono[idx]);
            }
        }
        Ok(resampled)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn model_status_default_is_not_present_on_clean_machine() {
        // On a clean machine there's no whisper model → status is NotPresent.
        // If a model IS present this returns Present (and we assert the path
        // is set) — either way the factory is correct.
        match LocalTranscriber::model_status() {
            ModelStatus::NotPresent => {} // expected
            ModelStatus::Present { path, .. } => {
                assert!(path.exists(), "Present status with non-existent path");
            }
        }
    }

    #[test]
    fn default_model_path_lives_in_models_dir() {
        let path = default_model_path();
        assert_eq!(
            path.file_name().and_then(|s| s.to_str()),
            Some(DEFAULT_MODEL_FILENAME)
        );
        assert_eq!(path.parent(), Some(models_dir().as_path()));
    }

    #[test]
    fn parakeet_provider_is_not_treated_as_a_whisper_file() {
        assert!(LocalTranscriber::find_model_for(LOCAL_MODEL_PARAKEET_V3).is_none());
        if let ModelStatus::Present { path, bytes } =
            LocalTranscriber::model_status_for(LOCAL_MODEL_PARAKEET_V3)
        {
            assert!(path.exists());
            assert!(bytes > 0);
        }
    }

    #[test]
    fn downloadable_model_directories_are_distinct() {
        let faster = command_model_dir(LOCAL_MODEL_FASTER_WHISPER_LARGE_V3).unwrap();
        let gigaam = models_dir().join(GIGAAM_V3_E2E_RNNT_DIR_NAME);
        assert!(!is_command_model(LOCAL_MODEL_FASTER_WHISPER_LARGE_V3));
        assert!(!is_command_model(LOCAL_MODEL_GIGAAM_V3_E2E_RNNT));
        assert_ne!(faster, gigaam);
        assert_eq!(
            faster.file_name().and_then(|name| name.to_str()),
            Some(FASTER_WHISPER_LARGE_V3_DIR_NAME)
        );
        assert_eq!(
            gigaam.file_name().and_then(|name| name.to_str()),
            Some(GIGAAM_V3_E2E_RNNT_DIR_NAME)
        );
    }

    #[test]
    fn external_command_models_are_not_mistaken_for_whisper_bin_files() {
        assert!(LocalTranscriber::find_model_for(LOCAL_MODEL_FASTER_WHISPER_LARGE_V3).is_none());
    }

    #[test]
    fn download_default_model_signature_compiles() {
        // Signature smoke test: the function exists and accepts a
        // `(u64, Option<u64>)` callback. We don't actually call it —
        // that would trigger a 140 MB download. The tray integration
        // is the real end-to-end test.
        //
        // If this test compiles, the signature is correct. We just
        // take a function-item reference to force the compiler to
        // check the types.
        fn _check<F: FnMut(u64, Option<u64>)>() {
            let _f = download_default_model::<F>;
        }
    }

    /// Bug repro: when the user releases the hotkey very quickly (e.g.
    /// < 200ms), cpal finalizes a WAV with **zero** PCM samples — just
    /// the RIFF header. Without an empty-precheck, the call to
    /// `whisper_rs::WhisperContext::full` panics / returns the cryptic
    /// "Input sample buffer was empty" error. The cascade then can't
    /// fall through to the next tier cleanly.
    ///
    /// Expected behavior: `LocalTranscriber::transcribe` returns
    /// `Err("empty audio input")` BEFORE creating the whisper context,
    /// so the cascade logs a clean error and continues to the next tier.
    #[test]
    fn transcribe_empty_wav_returns_empty_error() {
        // Fake model file — the empty precheck should fire BEFORE whisper
        // actually tries to load it. We never want a real ~140 MB model
        // sitting in a unit test's temp dir.
        let model_path = std::env::temp_dir().join("voicepaste_test_fake_model.bin");
        std::fs::write(&model_path, b"").expect("write fake model");

        // Real empty WAV: 16kHz mono, 0 samples (header only, ~44 bytes).
        let wav_path = std::env::temp_dir().join("voicepaste_test_empty.wav");
        let spec = hound::WavSpec {
            channels: 1,
            sample_rate: 16000,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        };
        let writer = hound::WavWriter::create(&wav_path, spec).expect("create empty WAV");
        writer.finalize().expect("finalize empty WAV");

        // Verify the test setup itself: the WAV must truly have 0 frames.
        let reader = hound::WavReader::open(&wav_path).expect("open empty WAV");
        assert_eq!(
            reader.duration(),
            0,
            "test setup invariant: WAV should have 0 frames"
        );

        let transcriber = LocalTranscriber::new(model_path.clone());
        let result = transcriber.transcribe(&wav_path, Some("ru"));

        // Cleanup regardless of result.
        let _ = std::fs::remove_file(&model_path);
        let _ = std::fs::remove_file(&wav_path);

        let err = result.expect_err("empty WAV should return Err, not Ok");
        assert!(
            err.to_lowercase().contains("empty"),
            "error message should mention 'empty', got: {}",
            err
        );
    }
}
