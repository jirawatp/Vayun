//! The speech files of this app, checked before the pinned runtime in `native/speech` reads them. Each detector and
//! recognizer is created, used and freed on the one thread that owns it.
use super::ear::{Commands, PauseWords, Silero};
use super::Recognizer;
use std::fs::{self, File, OpenOptions};
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Component, Path, PathBuf, Prefix};
use vayun_speech::{budget, sherpa};
use windows_sys::Win32::Storage::FileSystem::{GetDriveTypeW, FILE_ATTRIBUTE_REPARSE_POINT, FILE_SHARE_READ};

const ASR: &str = "sherpa-onnx-x-asr-160ms-streaming-zipformer-transducer-zh-en-int8-2026-06-05";
const VAD: &str = "silero_vad.onnx";
const API: &str = "windows-speech/lib/sherpa-onnx-c-api.dll";

fn local(path: &Path) -> Option<()> {
    let mut parts = path.components();
    let Component::Prefix(prefix) = parts.next()? else {
        return None;
    };
    let (Prefix::Disk(letter) | Prefix::VerbatimDisk(letter)) = prefix.kind() else {
        return None;
    };
    if parts.next()? != Component::RootDir {
        return None;
    }
    let drive = [u16::from(letter), 58, 92, 0];
    // SAFETY: NUL-terminated drive root. Require DRIVE_FIXED before any
    // filesystem access. A mapped network share is not a local model.
    if unsafe { GetDriveTypeW(drive.as_ptr()) } != 3 {
        return None;
    }
    let mut checked = PathBuf::from(prefix.as_os_str());
    checked.push(r"\");
    for part in parts {
        let Component::Normal(name) = part else { return None };
        let text = name.to_str()?;
        if text.contains([':', '\0']) || text.ends_with([' ', '.']) {
            return None;
        }
        checked.push(name);
        let info = fs::symlink_metadata(&checked).ok()?;
        if info.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return None;
        }
    }
    Some(())
}

fn pin(path: &Path) -> Option<File> {
    local(path)?;
    let file = OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .open(path)
        .ok()?;
    let info = file.metadata().ok()?;
    (info.is_file() && info.len() > 0 && info.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0).then_some(file)
}

fn model(bridge: &Path, key: &str, default: &str) -> Option<PathBuf> {
    let path = match std::env::var_os(key).filter(|v| !v.is_empty()) {
        Some(path) => bridge.join(path),
        None => {
            let profile = std::env::var_os("USERPROFILE").filter(|v| !v.is_empty()).or_else(|| {
                let mut drive = std::env::var_os("HOMEDRIVE")?;
                drive.push(std::env::var_os("HOMEPATH")?);
                Some(drive)
            })?;
            PathBuf::from(profile).join(".cache/vayun/voice").join(default)
        }
    };
    local(&path)?;
    Some(path)
}

fn check_models(folder: &Path) -> Option<Vec<File>> {
    // The DLL selects the first int8 (then other) ONNX file for each
    // transducer component. Pin all possible candidates through creation.
    let tokens = pin(&folder.join("tokens.txt"))?;
    let mut bytes = tokens.metadata().ok()?.len();
    if bytes > 16 * 1024 * 1024 {
        return None;
    }
    let mut files = vec![tokens];
    let mut components = [false; 3];
    for (i, entry) in fs::read_dir(folder).ok()?.enumerate() {
        if i >= 4096 {
            return None;
        }
        let path = entry.ok()?.path();
        if path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("onnx")) {
            let name = path.file_name()?.to_str()?.to_lowercase();
            for (index, stem) in ["encoder", "decoder", "joiner"].iter().enumerate() {
                if name.starts_with(*stem) {
                    components[index] = true;
                }
            }
            if files.len() >= 32 {
                return None;
            }
            let file = pin(&path)?;
            bytes = bytes.checked_add(file.metadata().ok()?.len())?;
            if bytes > 512 * 1024 * 1024 {
                return None;
            }
            files.push(file);
        }
    }
    components.into_iter().all(|present| present).then_some(files)
}

struct Installed {
    folder: PathBuf,
    _files: Vec<File>,
}

/// The Silero model, held open against replacement while it is loaded. Its
/// runtime libraries are here, and `vayun_speech` checks their hashes on use.
fn vad_files(bridge: &Path) -> Option<(PathBuf, Vec<File>)> {
    if !cfg!(target_arch = "x86_64") {
        return None;
    }
    local(bridge)?;
    if !crate::speech_resources::installed(bridge) {
        return None;
    }
    let vad = model(bridge, "VAYUN_VAD_MODEL", VAD)?;
    let detector = pin(&vad)?;
    if detector.metadata().ok()?.len() > 16 * 1024 * 1024 {
        return None;
    }
    Some((vad, vec![detector]))
}

fn installed(bridge: &Path) -> Option<Installed> {
    let (_, mut files) = vad_files(bridge)?;
    let folder = model(bridge, "VAYUN_VOICE_MODEL", ASR)?;
    files.extend(check_models(&folder)?);
    Some(Installed { folder, _files: files })
}

/// Metadata and readable files only, like [`models_ready`]. A spoken cloud
/// conversation needs the detector, not the local command recognizer.
pub(super) fn vad_ready(bridge: &Path) -> bool {
    vad_files(bridge).is_some()
}

/// Metadata and readable files only. Loading and hash/version checks
/// belong to an explicitly requested local session, never a status poll.
pub(crate) fn models_ready(bridge: &Path) -> bool {
    installed(bridge).is_some()
}

/// Silero alone: where an utterance starts and ends, and nothing about its
/// words.
pub(super) fn silero(bridge: &Path) -> Option<Silero> {
    let bridge = bridge.to_owned();
    Silero::open(move || {
        let (path, _files) = vad_files(&bridge)?;
        let mut vad = sherpa::Vad::new(&bridge.join(API), &path)?;
        Some(Box::new(move |pcm| vad.voiced(pcm)))
    })
}

/// The recognizer of short commands. It takes some seconds to load.
pub(super) fn commands(bridge: &Path) -> Option<Commands> {
    let files = installed(bridge)?;
    Some(Commands(sherpa::Spotter::new(&bridge.join(API), &files.folder)?))
}

pub(super) fn open(bridge: &Path) -> Option<Box<dyn Recognizer>> {
    Some(Box::new(PauseWords::new(silero(bridge)?, commands(bridge)?)))
}

/// Seconds since 1970 and since this computer started, as every writer of
/// the spending file counts them.
pub(super) fn clock() -> budget::Clock {
    // A clock before 1970 is no time: the ledger then takes the cap as reached.
    let wall = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(f64::NAN, |since| since.as_secs_f64());
    // SAFETY: takes no argument and only reads the system's tick count.
    let ticks = unsafe { windows_sys::Win32::System::SystemInformation::GetTickCount64() };
    budget::Clock {
        wall,
        mono: ticks as f64 / 1000.0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_without_the_packaged_speech_files_opens_no_detector_or_recognizer() {
        let folder = tempfile::tempdir().unwrap();
        for bridge in [folder.path(), Path::new("relative")] {
            assert!(!vad_ready(bridge) && !models_ready(bridge));
            assert!(silero(bridge).is_none() && commands(bridge).is_none() && open(bridge).is_none());
        }
    }

    #[test]
    fn the_spending_clock_counts_seconds_forward() {
        let (first, second) = (clock(), clock());
        assert!(first.wall > 1.0e9 && first.mono > 0.0);
        assert!(second.mono >= first.mono);
    }
}
