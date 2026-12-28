//! Native Windows runtime. Inspect a bounded PE header without loading a DLL,
//! starting a helper, opening a device or scanning the user's model cache.
//! The desktop driver is part of vayun.exe, so it has no files here. What an
//! update left of an earlier runtime or driver is never read and never used.
use super::{catalogue, linked, ASSET_LIMIT, BAD_CATALOG, BAD_RUNTIME};
use std::fs::{self, File};
use std::io::Read;
use std::path::Path;

const SPEECH: &str = "openskydive_bridge/vayun_speech.dll";
const VISION: &str = "openskydive_bridge/vayun_vision.dll";

fn directory(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|m| m.is_dir() && !linked(&m))
}

// The release binaries are native x64 PE32+ images. A header check distinguishes
// obvious corruption, the wrong architecture, an executable in a DLL slot and
// a managed (.NET) image, which has a CLR header in data directory 14.
// The speech loader separately verifies its pinned libraries before use.
fn image(path: &Path) -> bool {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return false;
    };
    if !meta.is_file() || linked(&meta) || !(4096..=ASSET_LIMIT).contains(&meta.len()) {
        return false;
    }
    let mut header = [0; 4096];
    if File::open(path)
        .and_then(|mut file| file.read_exact(&mut header))
        .is_err()
        || &header[..2] != b"MZ"
    {
        return false;
    }
    let offset = u32::from_le_bytes(header[60..64].try_into().unwrap()) as usize;
    let Some(pe) = header.get(offset..).filter(|bytes| bytes.len() >= 256) else {
        return false;
    };
    let flags = u16::from_le_bytes([pe[22], pe[23]]);
    let native = u32::from_le_bytes(pe[132..136].try_into().unwrap()) <= 14 || pe[248..256] == [0; 8];
    let dll = path.extension().is_some_and(|ext| ext == "dll");
    offset >= 64
        && &pe[..6] == b"PE\0\0\x64\x86"
        && pe[24..26] == [0x0b, 0x02]
        && native
        && flags & 2 != 0
        && (flags & 0x2000 != 0) == dll
}

pub(crate) fn speech_installed(dir: &Path) -> bool {
    dir.is_absolute()
        && directory(dir)
        && directory(&dir.join("openskydive_bridge"))
        && image(&dir.join(SPEECH))
        && crate::speech_resources::installed(dir)
        && crate::speech_resources::DLLS
            .iter()
            .all(|(path, _)| image(&dir.join(path)))
}

pub(in crate::doctor::native) fn inspect(dir: &Path) -> Result<(), &'static str> {
    if !speech_installed(dir) || !image(&dir.join(VISION)) {
        return Err(BAD_RUNTIME);
    }
    if !fs::symlink_metadata(dir.join("openskydive_bridge/providers.json")).is_ok_and(|m| m.is_file() && !linked(&m)) {
        return Err(BAD_CATALOG);
    }
    catalogue(dir)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::doctor::{self, Status};
    use crate::model_ref::ModelRef;

    fn marker(path: &Path, size: u64) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let mut bytes = [0u8; 4096];
        bytes[..2].copy_from_slice(b"MZ");
        bytes[60] = 128;
        bytes[128..134].copy_from_slice(b"PE\0\0\x64\x86");
        bytes[150] = 2;
        bytes[151] = if path.extension().unwrap() == "dll" { 0x20 } else { 0 };
        bytes[152..154].copy_from_slice(&[0x0b, 2]);
        bytes[260] = 16;
        fs::write(path, bytes).unwrap();
        File::options().write(true).open(path).unwrap().set_len(size).unwrap();
    }

    fn fixture() -> tempfile::TempDir {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        for name in [SPEECH, VISION] {
            marker(&dir.join(name), 4096);
        }
        for &(name, size) in crate::speech_resources::DLLS {
            marker(&dir.join(name), size);
        }
        fs::write(dir.join("openskydive_bridge/providers.json"), super::super::PROVIDERS).unwrap();
        temp
    }

    #[test]
    fn native_package_checks_only_its_own_files_and_reports_capabilities_separately() {
        let temp = fixture();
        let dir = temp.path();
        let model = ModelRef::parse("ollama/offline-check").unwrap();
        let rows = doctor::native::windows_checks(
            dir,
            doctor::native::Inputs {
                model: &model,
                address: None,
                key: None,
                policy: None,
                ping: false,
            },
        );
        assert_eq!(rows[2].name, "agent_runtime");
        assert_eq!(rows[2].status, Status::Ok);
        assert_eq!(rows[3], doctor::settings_local_model(dir, &model, true));
        assert_eq!(rows[3].status, Status::Warn);
        assert_eq!(rows[4].name, "cloud_voice");
        assert_eq!(rows[4].status, Status::Warn);
        if cfg!(target_arch = "x86_64") {
            for model in ["speech detector", "recognizer of spoken commands"] {
                assert!(rows[4].text.contains(model), "{model}");
            }
        }
        let (report, healthy) = doctor::json_report(&rows);
        assert!(healthy && !report.contains("Python") && !report.contains("imports"));
        assert!(!doctor::report(&rows, false).0.contains("Everything Vayun needs"));
        fs::write(dir.join("openskydive_bridge/providers.json"), b"[]").unwrap();
        assert_eq!(inspect(dir), Err(BAD_CATALOG));
    }

    #[test]
    fn missing_or_invalid_native_images_fail_without_loading_code() {
        let temp = fixture();
        let dir = temp.path();
        for (name, size) in [(SPEECH, 4096), (VISION, 4096)]
            .into_iter()
            .chain(crate::speech_resources::DLLS.iter().copied())
        {
            let file = dir.join(name);
            fs::remove_file(&file).unwrap();
            assert_eq!(inspect(dir), Err(BAD_RUNTIME));
            assert_eq!(speech_installed(dir), name == VISION);
            File::create(&file).unwrap().set_len(size).unwrap();
            assert_eq!(inspect(dir), Err(BAD_RUNTIME));
            marker(&file, size);
        }
        assert_eq!(inspect(dir), Ok(()));
        let file = dir.join(VISION);
        let original = fs::read(&file).unwrap();
        for (offset, value) in [(60, 0), (63, 255), (132, 0), (151, 0), (152, 0), (376, 1), (380, 72)] {
            let mut changed = original.clone();
            changed[offset] = value;
            fs::write(&file, changed).unwrap();
            assert_eq!(inspect(dir), Err(BAD_RUNTIME));
        }
    }

    #[test]
    fn what_an_update_leaves_of_the_interpreter_and_the_old_driver_changes_nothing() {
        let temp = fixture();
        let dir = temp.path();
        // Empty folders, packages a person installed, and files that a
        // running program kept in place during the update.
        for folder in [
            "windows-driver/os_adapter/windows/.build/%SystemDrive%",
            "screen-stream-win",
        ] {
            fs::create_dir_all(dir.join(folder)).unwrap();
        }
        for file in [
            "runtime/python.exe",
            "runtime/Lib/site-packages/torch/__init__.py",
            "openskydive_bridge/session.py",
            "windows-driver/manifest.json",
        ] {
            let path = dir.join(file);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, b"left over").unwrap();
        }
        assert_eq!(inspect(dir), Ok(()));
        assert!(speech_installed(dir));
        // They cannot stand in for a missing file of this version either.
        fs::remove_file(dir.join(VISION)).unwrap();
        assert_eq!(inspect(dir), Err(BAD_RUNTIME));
    }
}
