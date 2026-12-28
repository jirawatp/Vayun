//! The Windows speech worker and this setup code share model paths and a
//! cross-process cache lock. Status only reads metadata. The explicit Download
//! command fetches missing files and never writes to a configured override.
mod download;
#[cfg(feature = "native-runtime")]
mod local;
#[cfg(feature = "native-runtime")]
pub(crate) mod openai;

use super::{Models, Progress, NO_ANSWER};
use std::ffi::OsString;
use std::path::{Component, Path, PathBuf};

// Mirror the release in voice_models.py, local_words.py and speech_detect.py.
const ASR: &str = "sherpa-onnx-x-asr-160ms-streaming-zipformer-transducer-zh-en-int8-2026-06-05";
const ASR_BYTES: u64 = 134_370_008;
const VAD_BYTES: u64 = 643_854;
const VAD: &str = "silero_vad.onnx";
const VARIABLES: [&str; 2] = ["VAYUN_VOICE_MODEL", "VAYUN_VAD_MODEL"];
const BROKEN_SPEECH: &str = "The installed speech runtime is incomplete. Reinstall Vayun.";

// The package uses the Rust adapters and the two x64 DLLs pinned in
// native/speech/src/loader.rs. The loader verifies their digests on use.
// A status refresh only reads metadata. Release-built files vary in size.
#[cfg(not(feature = "native-runtime"))]
const SPEECH_FILES: &[&str] = &[
    "openskydive_bridge/local_words.py",
    "openskydive_bridge/speech_detect.py",
    "openskydive_bridge/voice_decide.py",
    "openskydive_bridge/voice_numbers.py",
    "openskydive_bridge/vayun_speech.dll",
];

#[cfg(not(feature = "native-runtime"))]
fn speech_installed(dir: &Path) -> bool {
    use std::os::windows::fs::MetadataExt;
    use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
    crate::speech_resources::installed(dir)
        && SPEECH_FILES.iter().all(|name| {
            dir.join(name)
                .symlink_metadata()
                .is_ok_and(|m| m.is_file() && m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0 && m.len() > 0)
        })
}

struct Layout {
    profile: PathBuf,
    // Relative overrides are relative to the speech worker's working directory.
    overrides: [Option<PathBuf>; 2],
    packages: Option<String>,
    #[cfg(feature = "native-runtime")]
    detector_only: bool,
}

impl Layout {
    #[cfg(feature = "native-runtime")]
    fn new(dir: &Path, var: impl Fn(&str) -> Option<OsString>) -> Option<Self> {
        let problem = (!crate::doctor::speech_installed(dir)).then(|| BROKEN_SPEECH.into());
        Self::paths(dir, var, problem)
    }

    #[cfg(feature = "native-runtime")]
    fn detector(dir: &Path, var: impl Fn(&str) -> Option<OsString>) -> Option<Self> {
        // Silero segments cloud audio. The local pause-word recognizer and
        // its override are irrelevant, even when that model is incomplete.
        let mut layout = Self::new(dir, |name| if name == VARIABLES[0] { None } else { var(name) })?;
        layout.detector_only = true;
        Some(layout)
    }

    #[cfg(not(feature = "native-runtime"))]
    fn new(dir: &Path, var: impl Fn(&str) -> Option<OsString>) -> Option<Self> {
        // Mirror backend::python. A broken checkout cannot borrow a working
        // bundle's packages or report a model download as sufficient.
        let checkout = dir.join(".venv");
        let in_checkout = checkout.is_dir();
        let (runtime, program) = if in_checkout {
            (checkout, "Scripts/python.exe")
        } else {
            (dir.join("runtime"), "python.exe")
        };
        if !runtime.join(program).is_file() {
            return None;
        }
        let site = runtime.join("Lib/site-packages");
        let required: &[&str] = if in_checkout {
            &["sherpa_onnx", "numpy", "websockets"]
        } else {
            &["numpy", "websockets"]
        };
        let missing: Vec<_> = required
            .iter()
            .copied()
            .filter(|name| !site.join(name).join("__init__.py").is_file())
            .collect();
        let packages = if !missing.is_empty() {
            Some(format!(
                "Python packages are not installed: {}. See docs/live-voice.md.",
                missing.join(", ")
            ))
        } else if !in_checkout && !speech_installed(dir) {
            Some(BROKEN_SPEECH.into())
        } else {
            None
        };
        Self::paths(dir, var, packages)
    }

    fn paths(dir: &Path, var: impl Fn(&str) -> Option<OsString>, packages: Option<String>) -> Option<Self> {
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
            packages,
            #[cfg(feature = "native-runtime")]
            detector_only: false,
        })
    }

    fn folder(&self) -> PathBuf {
        self.profile.join(".cache/vayun/voice")
    }

    fn missing(&self) -> [bool; 2] {
        let vad = self.overrides[1].clone().unwrap_or_else(|| self.folder().join(VAD));
        // This also runs under the cache lock just before publication.
        #[cfg(feature = "native-runtime")]
        if self.detector_only {
            return [false, !local::nonempty(&vad)];
        }
        let model = self.overrides[0].clone().unwrap_or_else(|| self.folder().join(ASR));
        #[cfg(feature = "native-runtime")]
        let missing = [!local::transducer(&model), !local::nonempty(&vad)];
        #[cfg(not(feature = "native-runtime"))]
        let missing = [!model.join("tokens.txt").is_file(), !vad.is_file()];
        missing
    }

    fn status(&self) -> Models {
        let missing = self.missing();
        let problem = (0..2)
            .find(|&i| self.overrides[i].is_some() && missing[i])
            .map(|i| format!("{} is set, but there is no speech model at its path.", VARIABLES[i]))
            .or_else(|| self.packages.clone());
        #[cfg(feature = "native-runtime")]
        let problem = problem.or_else(|| local::incomplete(&self.folder(), missing));
        Models {
            missing_bytes: u64::from(missing[0]) * ASR_BYTES + u64::from(missing[1]) * VAD_BYTES,
            problem,
        }
    }

    // Only the worker knows whether all candidate files can be pinned and
    // fit its limits. Preserve useful download and override diagnostics first.
    #[cfg(feature = "native-runtime")]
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
    #[cfg(feature = "native-runtime")]
    let status = layout.session_status(|| crate::native_voice::models_ready(dir));
    #[cfg(not(feature = "native-runtime"))]
    let status = layout.status();
    Some(status)
}

pub(super) fn download(dir: &Path, progress: impl Fn(Progress)) -> Result<(), String> {
    let layout = Layout::new(dir, |key| std::env::var_os(key)).ok_or(NO_ANSWER)?;
    download::run(&layout, progress)
}

#[cfg(feature = "native-runtime")]
pub(super) fn detector_status(dir: &Path) -> Result<Models, String> {
    let layout = Layout::detector(dir, |key| std::env::var_os(key)).ok_or(NO_ANSWER)?;
    Ok(layout.session_status(|| crate::native_voice::vad_ready(dir)))
}

#[cfg(feature = "native-runtime")]
pub(super) fn download_detector(dir: &Path, progress: impl Fn(Progress)) -> Result<(), String> {
    let layout = Layout::detector(dir, |key| std::env::var_os(key)).ok_or(NO_ANSWER)?;
    download::run(&layout, progress)
}

#[cfg(all(test, not(feature = "native-runtime")))]
mod tests {
    use super::*;
    use std::fs;
    use std::time::Instant;

    fn speech_files() -> impl Iterator<Item = (&'static str, Option<u64>)> {
        SPEECH_FILES.iter().map(|&file| (file, None)).chain(
            crate::speech_resources::DLLS
                .iter()
                .map(|&(file, size)| (file, Some(size))),
        )
    }

    fn fixture() -> tempfile::TempDir {
        let tmp = tempfile::tempdir().unwrap();
        let runtime = tmp.path().join("runtime");
        for pkg in ["certifi", "numpy", "websockets"] {
            let dir = runtime.join("Lib/site-packages").join(pkg);
            fs::create_dir_all(&dir).unwrap();
            fs::write(dir.join("__init__.py"), []).unwrap();
        }
        fs::write(runtime.join("python.exe"), []).unwrap();
        for (relative, size) in speech_files() {
            let path = tmp.path().join(relative);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::File::create(path).unwrap().set_len(size.unwrap_or(1)).unwrap();
        }
        tmp
    }

    #[test]
    fn an_installed_speech_worker_needs_the_native_files_even_with_models_and_old_python_bindings() {
        let root = fixture();
        let dir = root.path();
        let cache = dir.join(".cache/vayun/voice");
        fs::create_dir_all(cache.join(ASR)).unwrap();
        fs::write(cache.join(ASR).join("tokens.txt"), []).unwrap();
        fs::write(cache.join(VAD), []).unwrap();
        let layout = || Layout::new(dir, |key| (key == "USERPROFILE").then(|| dir.into())).unwrap();
        let binding = dir.join("runtime/Lib/site-packages/sherpa_onnx/__init__.py");
        assert!(!binding.exists());
        assert_eq!(
            layout().status(),
            Models {
                missing_bytes: 0,
                problem: None
            }
        );
        fs::create_dir_all(binding.parent().unwrap()).unwrap();
        fs::write(binding, b"old package").unwrap();
        for (relative, size) in speech_files() {
            let path = dir.join(relative);
            fs::remove_file(&path).unwrap();
            let blocked = layout();
            assert_eq!(blocked.status().problem.as_deref(), Some(BROKEN_SPEECH));
            assert_eq!(download::run(&blocked, |_| panic!()).unwrap_err(), BROKEN_SPEECH);
            fs::write(&path, []).unwrap();
            assert_eq!(layout().status().problem.as_deref(), Some(BROKEN_SPEECH));
            if let Some(n) = size {
                fs::File::create(&path).unwrap().set_len(n - 1).unwrap();
                assert_eq!(layout().status().problem.as_deref(), Some(BROKEN_SPEECH));
            }
            fs::File::create(&path).unwrap().set_len(size.unwrap_or(1)).unwrap();
            assert_eq!(layout().status().problem, None);
        }
    }

    #[test]
    fn local_model_totals_match_the_two_independent_downloads() {
        let root = fixture();
        let profile = root.path().join("ผู้ใช้");
        let folder = profile.join(".cache/vayun/voice");
        let asr = folder.join(ASR);
        fs::create_dir_all(&asr).unwrap();
        let check = |bytes| {
            let found = inspect(root.path(), |key| {
                (key == "USERPROFILE").then(|| profile.as_os_str().to_owned())
            });
            assert_eq!(
                found,
                Some(Models {
                    missing_bytes: bytes,
                    problem: None
                })
            );
        };
        check(135_013_862);
        fs::write(asr.join("tokens.txt"), []).unwrap();
        check(643_854);
        fs::write(folder.join(VAD), []).unwrap();
        check(0);
        fs::remove_file(asr.join("tokens.txt")).unwrap();
        check(134_370_008);
    }

    #[test]
    fn explicit_paths_have_priority_and_invalid_overrides_cannot_enable_voice() {
        let root = fixture();
        let dir = root.path();
        let check = || {
            inspect(dir, |key| match key {
                "USERPROFILE" => Some(dir.into()),
                "VAYUN_VOICE_MODEL" => Some(dir.join("speech").into()),
                "VAYUN_VAD_MODEL" => Some(dir.join("vad").into()),
                _ => None,
            })
            .unwrap()
        };
        assert!(check().problem.unwrap().starts_with("VAYUN_VOICE_MODEL "));
        fs::create_dir(dir.join("speech")).unwrap();
        fs::write(dir.join("speech/tokens.txt"), []).unwrap();
        assert!(check().problem.unwrap().starts_with("VAYUN_VAD_MODEL "));
        fs::write(dir.join("vad"), []).unwrap();
        assert_eq!(
            check(),
            Models {
                missing_bytes: 0,
                problem: None
            }
        );
    }

    #[test]
    fn checkout_and_missing_profiles_are_distinct_from_a_broken_bundle() {
        let root = fixture();
        let dir = root.path();
        let vars = |key: &str| (key == "USERPROFILE").then(|| dir.into());
        assert!(inspect(dir, |_| None).is_none());
        let relative = inspect(dir, |k| vars(k).or_else(|| Some("relative".into()))).unwrap();
        assert!(relative.problem.unwrap().starts_with("VAYUN_VOICE_MODEL "));
        fs::create_dir(dir.join("relative")).unwrap();
        fs::write(dir.join("relative/tokens.txt"), []).unwrap();
        let models = inspect(dir, |k| match k {
            "VAYUN_VOICE_MODEL" => Some("relative".into()),
            _ => vars(k),
        })
        .unwrap();
        assert_eq!(models.missing_bytes, VAD_BYTES);
        assert_eq!(models.problem, None);
        fs::create_dir(dir.join(".venv")).unwrap();
        assert!(inspect(dir, vars).is_none());
        fs::remove_dir(dir.join(".venv")).unwrap();
        fs::remove_file(dir.join("runtime/Lib/site-packages/numpy/__init__.py")).unwrap();
        assert_eq!(
            inspect(dir, vars).unwrap().problem.as_deref(),
            Some("Python packages are not installed: numpy. See docs/live-voice.md.")
        );
    }

    #[test]
    fn checkout_checks_its_own_packages_and_keeps_overrides_relative_to_the_bridge() {
        let root = fixture();
        let dir = root.path();
        let venv = dir.join(".venv");
        let site = venv.join("Lib/site-packages");
        fs::create_dir_all(venv.join("Scripts")).unwrap();
        fs::write(venv.join("Scripts/python.exe"), []).unwrap();
        let status = || {
            Layout::new(dir, |key| match key {
                "USERPROFILE" => Some(dir.into()),
                "VAYUN_VOICE_MODEL" => Some("speech".into()),
                "VAYUN_VAD_MODEL" => Some(dir.join("vad.onnx").into()),
                _ => None,
            })
            .unwrap()
        };
        let missing = status();
        assert_eq!(missing.status().missing_bytes, ASR_BYTES + VAD_BYTES);
        assert!(missing.status().problem.unwrap().starts_with("VAYUN_VOICE_MODEL "));
        fs::create_dir(dir.join("speech")).unwrap();
        fs::write(dir.join("speech/tokens.txt"), []).unwrap();
        fs::write(dir.join("vad.onnx"), []).unwrap();
        for pkg in ["numpy", "websockets"] {
            let path = site.join(pkg);
            fs::create_dir_all(&path).unwrap();
            fs::write(path.join("__init__.py"), []).unwrap();
        }
        let blocked = status();
        let problem = "Python packages are not installed: sherpa_onnx. See docs/live-voice.md.";
        assert_eq!(blocked.status().problem.as_deref(), Some(problem));
        assert_eq!(download::run(&blocked, |_| panic!()).unwrap_err(), problem);
        fs::create_dir(site.join("sherpa_onnx")).unwrap();
        fs::write(site.join("sherpa_onnx/__init__.py"), []).unwrap();
        fs::remove_file(dir.join("openskydive_bridge/vayun_speech.dll")).unwrap();
        let ready = status();
        assert_eq!(
            ready.status(),
            Models {
                missing_bytes: 0,
                problem: None
            }
        );
        assert!(download::run(&ready, |_| panic!()).is_ok());
        assert!(!ready.folder().exists());
    }

    #[test]
    #[ignore = "manual comparison with one staged Windows interpreter"]
    fn compare_packaged_status() {
        compare_status(Path::new(env!("CARGO_MANIFEST_DIR")).join("target/release/bridge"));
    }

    #[test]
    #[ignore = "manual comparison with one checkout interpreter"]
    fn compare_checkout_status() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../bridge");
        assert!(dir.join(".venv/Scripts/python.exe").is_file());
        compare_status(dir);
    }

    fn compare_status(dir: PathBuf) {
        let profile = tempfile::tempdir().unwrap();
        let env = |name: &str| (name == "USERPROFILE").then(|| profile.path().into());
        let mut cmd = super::super::command(&dir, false);
        // Only these ignored comparisons import the reference module from
        // the checkout. Each starts one interpreter without the download flag.
        cmd.current_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("../bridge"));
        cmd.env_clear()
            .env("USERPROFILE", profile.path())
            .env("PYTHONDONTWRITEBYTECODE", "1");
        for name in [
            "SYSTEMROOT",
            "WINDIR",
            "TEMP",
            "TMP",
            "PATH",
            "LOCALAPPDATA",
            "SYSTEMDRIVE",
        ] {
            if let Some(value) = std::env::var_os(name) {
                cmd.env(name, value);
            }
        }
        let begin = Instant::now();
        let output = crate::login_env::output_within(cmd, super::super::MODELS_TIMEOUT).unwrap();
        let expected: Models = serde_json::from_str(output.trim()).unwrap();
        let before = begin.elapsed();
        let begin = Instant::now();
        let actual = inspect(&dir, env).unwrap();
        let first = begin.elapsed();
        assert_eq!(actual, expected);
        assert_eq!(expected.missing_bytes, ASR_BYTES + VAD_BYTES);
        let mut warm = Vec::new();
        for _ in 0..30 {
            let start = Instant::now();
            let value = inspect(&dir, env).unwrap();
            warm.push(start.elapsed());
            assert_eq!(value, expected);
        }
        warm.sort_unstable();
        println!(
            "Voice status: Python {:?}, Rust first {:?}, Rust warm median {:?}, p95 {:?}",
            before,
            first,
            (warm[14] + warm[15]) / 2,
            warm[28]
        );
    }
}
