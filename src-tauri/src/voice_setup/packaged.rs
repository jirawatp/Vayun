//! Local file checks for the standard Windows bundle. The download and
//! non-standard interpreters still own their setup and error reporting.
use super::Models;
use std::ffi::OsString;
use std::path::{Path, PathBuf};

// Mirror the release in voice_models.py, local_words.py and speech_detect.py.
// The manual comparison below exercises the actual packaged Python as well.
const ASR: &str = "sherpa-onnx-x-asr-160ms-streaming-zipformer-transducer-zh-en-int8-2026-06-05";
const ASR_BYTES: u64 = 134_370_008;
const VAD_BYTES: u64 = 643_854;
const VAD: &str = "silero_vad.onnx";

fn path(value: Option<OsString>, default: PathBuf) -> Option<(PathBuf, bool)> {
    let Some(value) = value.filter(|v| !v.is_empty()) else {
        return Some((default, false));
    };
    let configured = PathBuf::from(value);
    configured.is_absolute().then_some((configured, true))
}

pub(super) fn inspect(dir: &Path, var: impl Fn(&str) -> Option<OsString>) -> Option<Models> {
    let runtime = dir.join("runtime");
    if dir.join(".venv").is_dir() || !runtime.join("python.exe").is_file() {
        return None;
    }
    // Let Python explain a missing dependency or a custom environment. No
    // credentials, audio devices, downloads or package imports on this path.
    let site = runtime.join("Lib/site-packages");
    for name in ["certifi", "sherpa_onnx", "numpy", "websockets"] {
        if !site.join(name).join("__init__.py").is_file() {
            return None;
        }
    }
    let profile = PathBuf::from(var("USERPROFILE")?);
    if !profile.is_absolute() {
        return None;
    }
    let base = profile.join(".cache/vayun/voice");
    let (model, explicit_model) = path(var("VAYUN_VOICE_MODEL"), base.join(ASR))?;
    let (vad, explicit_vad) = path(var("VAYUN_VAD_MODEL"), base.join(VAD))?;
    let asr_missing = !model.join("tokens.txt").is_file();
    let vad_missing = !vad.is_file();
    let problem = if explicit_model && asr_missing {
        Some("VAYUN_VOICE_MODEL")
    } else if explicit_vad && vad_missing {
        Some("VAYUN_VAD_MODEL")
    } else {
        None
    };
    Some(Models {
        missing_bytes: u64::from(asr_missing) * ASR_BYTES + u64::from(vad_missing) * VAD_BYTES,
        problem: problem.map(|name| format!("{name} is set, but there is no speech model at its path.")),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::time::Instant;

    fn fixture() -> tempfile::TempDir {
        let tmp = tempfile::tempdir().unwrap();
        let runtime = tmp.path().join("runtime");
        for pkg in ["certifi", "sherpa_onnx", "numpy", "websockets"] {
            let dir = runtime.join("Lib/site-packages").join(pkg);
            fs::create_dir_all(&dir).unwrap();
            fs::write(dir.join("__init__.py"), []).unwrap();
        }
        fs::write(runtime.join("python.exe"), []).unwrap();
        tmp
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
    fn uncertain_layouts_delegate_to_the_interpreter() {
        let root = fixture();
        let dir = root.path();
        let vars = |key: &str| (key == "USERPROFILE").then(|| dir.into());
        assert!(inspect(dir, |_| None).is_none());
        assert!(inspect(dir, |k| vars(k).or_else(|| Some("relative".into()))).is_none());
        fs::create_dir(dir.join(".venv")).unwrap();
        assert!(inspect(dir, vars).is_none());
        fs::remove_dir(dir.join(".venv")).unwrap();
        fs::remove_file(dir.join("runtime/Lib/site-packages/numpy/__init__.py")).unwrap();
        assert!(inspect(dir, vars).is_none());
    }

    #[test]
    #[ignore = "manual comparison with one staged Windows interpreter"]
    fn compare_packaged_status() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/release/bridge");
        let profile = tempfile::tempdir().unwrap();
        let env = |name: &str| (name == "USERPROFILE").then(|| profile.path().into());
        let mut cmd = super::super::command(&dir, false);
        cmd.env_clear().env("USERPROFILE", profile.path());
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
