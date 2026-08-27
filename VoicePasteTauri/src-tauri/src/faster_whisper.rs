//! Built-in, isolated faster-whisper runtime.
//!
//! The model files and Python environment live under VoicePaste's data directory.
//! No shell is used for either provisioning or transcription, so an audio path can
//! never be interpreted as code on macOS, Windows, or Ubuntu.

use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};

use crate::{local_transcriber, transcription_service::TranscriptionService};

const RUNTIME_DIR: &str = "runtime";
const RUNNER_NAME: &str = "voicepaste_faster_whisper.py";
const READY_NAME: &str = "faster-whisper-1.2.1.ready";
const PACKAGE: &str = "faster-whisper==1.2.1";

const RUNNER: &str = r#"import argparse
from pathlib import Path
from faster_whisper import WhisperModel

parser = argparse.ArgumentParser()
parser.add_argument("--model-dir", required=True)
parser.add_argument("--input-path", required=True)
parser.add_argument("--output-path", required=True)
parser.add_argument("--language", default="auto")
args = parser.parse_args()

language = None if args.language in ("", "auto") else args.language
model = WhisperModel(args.model_dir, device="cpu", compute_type="int8")
segments, _ = model.transcribe(args.input_path, language=language, vad_filter=False)
text = "".join(segment.text for segment in segments).strip()
Path(args.output_path).write_text(text, encoding="utf-8")
"#;

pub struct FasterWhisperService {
    python: PathBuf,
    runner: PathBuf,
    model_dir: PathBuf,
}

impl FasterWhisperService {
    pub fn load(model_dir: PathBuf) -> Result<Self, String> {
        let python = runtime_python().ok_or_else(|| {
            "Faster-Whisper runtime is not installed; download the model again to finish setup"
                .to_string()
        })?;
        let runner = runtime_dir().join(RUNNER_NAME);
        if !runner.is_file() || !runtime_dir().join(READY_NAME).is_file() {
            return Err(
                "Faster-Whisper runtime is incomplete; download the model again to repair it"
                    .to_string(),
            );
        }
        Ok(Self {
            python,
            runner,
            model_dir,
        })
    }
}

impl TranscriptionService for FasterWhisperService {
    fn transcribe(&self, file_path: &Path, language_code: Option<&str>) -> Result<String, String> {
        let output_path = std::env::temp_dir().join(format!(
            "voicepaste-faster-whisper-{}-{}.txt",
            std::process::id(),
            chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()
        ));
        let language = language_code.unwrap_or("auto");
        let output = Command::new(&self.python)
            .arg(&self.runner)
            .arg("--model-dir")
            .arg(&self.model_dir)
            .arg("--input-path")
            .arg(file_path)
            .arg("--output-path")
            .arg(&output_path)
            .arg("--language")
            .arg(language)
            .output()
            .map_err(|error| format!("failed to start built-in Faster-Whisper runtime: {error}"))?;
        let text = fs::read_to_string(&output_path)
            .unwrap_or_default()
            .trim()
            .to_string();
        let _ = fs::remove_file(&output_path);
        if output.status.success() && !text.is_empty() {
            Ok(text)
        } else {
            let detail = String::from_utf8_lossy(&output.stderr).trim().to_string();
            Err(if detail.is_empty() {
                "Faster-Whisper returned no transcription".to_string()
            } else {
                format!("Faster-Whisper failed: {detail}")
            })
        }
    }
}

pub fn is_ready() -> bool {
    runtime_python().is_some()
        && runtime_dir().join(RUNNER_NAME).is_file()
        && runtime_dir().join(READY_NAME).is_file()
}

/// Provision a user-local virtual environment. Every executable is invoked with
/// fixed arguments; this deliberately never goes through `sh`, `cmd`, or PowerShell.
pub fn ensure_runtime() -> Result<(), String> {
    let dir = runtime_dir();
    let python = match runtime_python() {
        Some(existing) => existing,
        None => create_runtime(&dir)?,
    };
    run(
        &python,
        [
            "-m",
            "pip",
            "install",
            "--disable-pip-version-check",
            "--no-input",
            "--upgrade",
            PACKAGE,
        ],
    )?;
    fs::write(dir.join(RUNNER_NAME), RUNNER)
        .map_err(|error| format!("could not write Faster-Whisper runner: {error}"))?;
    run(&python, ["-c", "import ctranslate2, faster_whisper"])?;
    fs::write(dir.join(READY_NAME), PACKAGE)
        .map_err(|error| format!("could not mark Faster-Whisper runtime ready: {error}"))
}

fn runtime_dir() -> PathBuf {
    local_transcriber::models_dir().join(RUNTIME_DIR)
}

fn runtime_python() -> Option<PathBuf> {
    let dir = runtime_dir();
    #[cfg(target_os = "windows")]
    let path = dir.join("Scripts").join("python.exe");
    #[cfg(not(target_os = "windows"))]
    let path = dir.join("bin").join("python3");
    path.is_file().then_some(path)
}

fn create_runtime(dir: &Path) -> Result<PathBuf, String> {
    let parent = dir
        .parent()
        .ok_or_else(|| "invalid VoicePaste runtime directory".to_string())?;
    fs::create_dir_all(parent)
        .map_err(|error| format!("could not create runtime directory: {error}"))?;
    #[cfg(target_os = "windows")]
    let launchers: &[(&str, &[&str])] =
        &[("py", &["-3", "-m", "venv"]), ("python", &["-m", "venv"])];
    #[cfg(not(target_os = "windows"))]
    let launchers: &[(&str, &[&str])] =
        &[("python3", &["-m", "venv"]), ("python", &["-m", "venv"])];
    let mut errors = Vec::new();
    for (program, args) in launchers {
        let status = Command::new(program).args(*args).arg(dir).status();
        match status {
            Ok(status) if status.success() => {
                return runtime_python()
                    .ok_or_else(|| "Python created a runtime without its interpreter".to_string())
            }
            Ok(status) => errors.push(format!("{program} exited with {status}")),
            Err(error) => errors.push(format!("{program}: {error}")),
        }
    }
    Err(format!(
        "Faster-Whisper needs Python 3.9 or newer to create its isolated runtime ({})",
        errors.join("; ")
    ))
}

fn run<const N: usize>(python: &Path, args: [&str; N]) -> Result<(), String> {
    let output = Command::new(python)
        .args(args)
        .output()
        .map_err(|error| format!("could not start Python runtime: {error}"))?;
    if output.status.success() {
        Ok(())
    } else {
        Err(format!(
            "runtime setup failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runner_uses_only_explicit_arguments() {
        assert!(RUNNER.contains("argparse.ArgumentParser"));
        assert!(!RUNNER.contains("shell=True"));
        assert!(RUNNER.contains("Path(args.output_path).write_text"));
    }

    /// Opt-in real canary: uses the exact model downloader, runtime provisioner,
    /// and subprocess service used by the settings Download button.
    #[test]
    #[ignore = "requires FASTER_WHISPER_TEST_WAV; downloads the large-v3 model once"]
    fn downloads_and_transcribes_real_wav() {
        let wav = std::env::var("FASTER_WHISPER_TEST_WAV")
            .expect("set FASTER_WHISPER_TEST_WAV to a spoken WAV file");
        crate::local_transcriber::download_command_model(
            crate::local_transcriber::LOCAL_MODEL_FASTER_WHISPER_LARGE_V3,
            |_, _| {},
        )
        .expect("download large-v3");
        ensure_runtime().expect("provision isolated runtime");
        let model_dir = crate::local_transcriber::find_faster_whisper_model_dir()
            .expect("downloaded large-v3 directory");
        let text = FasterWhisperService::load(model_dir)
            .expect("load built-in Faster-Whisper runtime")
            .transcribe(Path::new(&wav), Some("ru"))
            .expect("transcribe WAV");
        assert!(
            !text.trim().is_empty(),
            "Faster-Whisper returned an empty transcript"
        );
        eprintln!("Faster-Whisper transcript: {text}");
    }
}
