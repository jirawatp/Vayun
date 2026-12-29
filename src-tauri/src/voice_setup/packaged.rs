//! The Windows speech worker and this setup code share model paths and a
//! cross-process cache lock. Status only reads metadata. The explicit Download
//! command fetches missing files and never writes to a configured override.
pub(crate) mod cloud;
mod download;
mod local;

use super::{Models, Progress, NO_ANSWER};
use std::ffi::OsString;
use std::path::{Component, Path, PathBuf};

// The bridge downloads the same release (voice_models.py).
const ASR: &str = "sherpa-onnx-x-asr-160ms-streaming-zipformer-transducer-zh-en-int8-2026-06-05";
const ASR_BYTES: u64 = 134_370_008;
const VAD_BYTES: u64 = 643_854;
const VAD: &str = "silero_vad.onnx";
const VARIABLES: [&str; 2] = ["VAYUN_VOICE_MODEL", "VAYUN_VAD_MODEL"];
const BROKEN_SPEECH: &str = "The installed speech runtime is incomplete. Reinstall Vayun.";

struct Layout {
    profile: PathBuf,
    // Relative overrides are relative to the speech worker's working directory.
    overrides: [Option<PathBuf>; 2],
    // What is wrong with the installed speech libraries.
    runtime: Option<String>,
}

impl Layout {
    fn new(dir: &Path, var: impl Fn(&str) -> Option<OsString>) -> Option<Self> {
        let problem = (!crate::doctor::speech_installed(dir)).then(|| BROKEN_SPEECH.into());
        Self::paths(dir, var, problem)
    }

    fn paths(dir: &Path, var: impl Fn(&str) -> Option<OsString>, runtime: Option<String>) -> Option<Self> {
        let profile = match var("USERPROFILE").filter(|v| !v.is_empty()) {
            Some(home) => PathBuf::from(home),
            None => {
                let mut home = var("HOMEDRIVE").unwrap_or_default();
                home.push(var("HOMEPATH")?);
                PathBuf::from(home)
            }
        };
        if !profile.is_absolute() || profile.components().any(|c| c == Component::ParentDir) {
            return None;
        }
        let overrides = VARIABLES.map(|name| var(name).filter(|v| !v.is_empty()).map(|v| dir.join(v)));
        Some(Self {
            profile,
            overrides,
            runtime,
        })
    }

    fn folder(&self) -> PathBuf {
        self.profile.join(".cache/vayun/voice")
    }

    fn missing(&self) -> [bool; 2] {
        // This also runs under the cache lock just before publication.
        let vad = self.overrides[1].clone().unwrap_or_else(|| self.folder().join(VAD));
        let model = self.overrides[0].clone().unwrap_or_else(|| self.folder().join(ASR));
        [!local::transducer(&model), !local::nonempty(&vad)]
    }

    fn status(&self) -> Models {
        let missing = self.missing();
        let problem = (0..2)
            .find(|&i| self.overrides[i].is_some() && missing[i])
            .map(|i| format!("{} is set, but there is no speech model at its path.", VARIABLES[i]))
            .or_else(|| self.runtime.clone())
            .or_else(|| local::incomplete(&self.folder(), missing));
        Models {
            missing_bytes: u64::from(missing[0]) * ASR_BYTES + u64::from(missing[1]) * VAD_BYTES,
            problem,
        }
    }

    // Only the worker knows whether all candidate files can be pinned and
    // fit its limits. Preserve useful download and override diagnostics first.
    fn session_status(&self, ready: impl FnOnce() -> bool) -> Models {
        let mut status = self.status();
        if status.problem.is_none() && status.missing_bytes == 0 && !ready() {
            status.problem = Some("Check the local speech files and model size limits.".into());
        }
        status
    }
}

pub(super) fn inspect(dir: &Path, var: impl Fn(&str) -> Option<OsString>) -> Option<Models> {
    let layout = Layout::new(dir, var)?;
    Some(layout.session_status(|| crate::native_voice::models_ready(dir)))
}

pub(super) fn download(dir: &Path, progress: impl Fn(Progress)) -> Result<(), String> {
    let layout = Layout::new(dir, |key| std::env::var_os(key)).ok_or(NO_ANSWER)?;
    download::run(&layout, progress)
}
