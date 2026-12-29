//! Check the same files selected by native/speech/src/sherpa.rs. No model
//! weights are read and no inference session or cloud connection is opened.
use super::{ASR, VAD};
use std::fs;
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};
use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;

pub(super) fn nonempty(path: &Path) -> bool {
    path.to_str().is_some()
        && fs::symlink_metadata(path)
            .is_ok_and(|m| m.is_file() && m.len() > 0 && m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0)
}

pub(super) fn transducer(dir: &Path) -> bool {
    if !fs::symlink_metadata(dir).is_ok_and(|m| m.is_dir() && m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0)
        || !nonempty(&dir.join("tokens.txt"))
    {
        return false;
    }
    let Ok(files) = fs::read_dir(dir) else {
        return false;
    };
    let mut chosen: [Option<(bool, String, PathBuf)>; 3] = [None, None, None];
    // Bound the status scan just like the native speech worker.
    for (index, entry) in files.enumerate() {
        if index >= 4096 {
            return false;
        }
        let Ok(entry) = entry else {
            return false;
        };
        let Some(name) = entry.file_name().to_str().map(str::to_lowercase) else {
            continue;
        };
        if !name.ends_with(".onnx") {
            continue;
        }
        let Some(index) = ["encoder", "decoder", "joiner"]
            .iter()
            .position(|stem| name.starts_with(*stem))
        else {
            continue;
        };
        // An empty preferred int8 file cannot fall back to a full precision
        // model that the speech loader would never choose.
        let candidate = (!name.ends_with(".int8.onnx"), name, entry.path());
        if chosen[index].as_ref().is_none_or(|prior| &candidate < prior) {
            chosen[index] = Some(candidate);
        }
    }
    chosen
        .iter()
        .all(|part| part.as_ref().is_some_and(|(_, _, path)| nonempty(path)))
}

// The atomic installer can preserve an unfinished ASR folder without tokens.
// It will never replace existing tokens or an existing VAD file.
pub(super) fn incomplete(folder: &Path, missing: [bool; 2]) -> Option<String> {
    let files = [folder.join(ASR).join("tokens.txt"), folder.join(VAD)];
    for (missing, file) in missing.into_iter().zip(files) {
        if missing {
            match fs::symlink_metadata(file) {
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                Ok(m) if m.is_file() && m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0 => {
                    return Some("Some local speech files are incomplete. Move the affected model aside before downloading again.".into());
                }
                _ => return Some(super::download::UNSAFE.into()),
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::super::{download, Layout, ASR_BYTES, BROKEN_SPEECH, VAD_BYTES};
    use super::*;
    use crate::voice_setup::{cloud_models, Models, CLOUD_UNAVAILABLE};

    fn put_model(folder: &Path) {
        fs::create_dir_all(folder).unwrap();
        for name in ["tokens.txt", "encoder.onnx", "Decoder.int8.ONNX", "joiner.onnx"] {
            fs::write(folder.join(name), b"model").unwrap();
        }
    }

    #[test]
    fn native_status_requires_all_transducer_parts_and_nonempty_vad() {
        let temp = tempfile::tempdir().unwrap();
        let profile = temp.path();
        let layout = Layout::paths(profile, |k| (k == "USERPROFILE").then(|| profile.into()), None).unwrap();
        let folder = layout.folder();
        assert_eq!(layout.status().missing_bytes, ASR_BYTES + VAD_BYTES);
        let asr = folder.join(ASR);
        put_model(&asr);
        assert_eq!(layout.status().missing_bytes, VAD_BYTES);
        fs::write(folder.join(VAD), []).unwrap();
        let invalid = layout.status().problem.unwrap();
        assert_eq!(download::run(&layout, |_| panic!()).unwrap_err(), invalid);
        fs::write(folder.join(VAD), b"vad").unwrap();
        assert_eq!(
            layout.status(),
            Models {
                missing_bytes: 0,
                problem: None
            }
        );
        assert_eq!(download::run(&layout, |_| panic!()), Ok(()));
        fs::write(asr.join("encoder.int8.onnx"), []).unwrap();
        assert_eq!(layout.status().missing_bytes, ASR_BYTES);
        assert!(layout.status().problem.is_some());
        fs::remove_file(asr.join("encoder.int8.onnx")).unwrap();
        fs::remove_file(asr.join("joiner.onnx")).unwrap();
        assert!(layout.status().problem.is_some());
        fs::remove_file(asr.join("tokens.txt")).unwrap();
        assert_eq!(layout.status().problem, None);
    }

    #[test]
    fn relative_overrides_follow_the_bridge_and_no_unspecified_cloud_provider_can_start() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        let var = |key: &str| match key {
            "USERPROFILE" => Some(dir.into()),
            "VAYUN_VOICE_MODEL" => Some("speech".into()),
            "VAYUN_VAD_MODEL" => Some("vad".into()),
            _ => None,
        };
        let layout = Layout::paths(dir, var, None).unwrap();
        assert!(layout.status().problem.unwrap().starts_with("VAYUN_VOICE_MODEL "));
        put_model(&dir.join("speech"));
        assert!(layout.status().problem.unwrap().starts_with("VAYUN_VAD_MODEL "));
        fs::write(dir.join("vad"), b"vad").unwrap();
        assert_eq!(
            layout.status(),
            Models {
                missing_bytes: 0,
                problem: None
            }
        );
        let actual = Layout::new(dir, var).unwrap();
        assert_eq!(actual.status().problem.as_deref(), Some(BROKEN_SPEECH));
        assert_eq!(download::run(&actual, |_| panic!()).unwrap_err(), BROKEN_SPEECH);
        assert_eq!(cloud_models(dir).unwrap().problem.as_deref(), Some(CLOUD_UNAVAILABLE));
        assert!(!layout.folder().exists());
    }

    #[test]
    fn without_a_usable_profile_no_model_folder_is_named() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        let profile = |path: &Path| {
            let path = path.to_owned();
            Layout::new(dir, move |key| (key == "USERPROFILE").then(|| path.clone().into()))
        };
        assert!(Layout::new(dir, |_| None).is_none());
        assert!(profile(Path::new("relative")).is_none());
        assert!(profile(&dir.join("..")).is_none());
        assert!(profile(dir).is_some());
    }
}
