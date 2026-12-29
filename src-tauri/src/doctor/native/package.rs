//! Inspect a bounded PE header without loading a DLL, starting a helper, opening
//! a device or scanning the user's model cache. This checks the package, not its
//! authenticity. The desktop driver is part of vayun.exe, so it has no files here.
//! What an update left of an earlier runtime or driver is never read or used.
use serde_json::Value;
use std::fs::{self, File};
use std::io::Read;
use std::path::Path;

const BAD_RUNTIME: &str = "Missing or unreadable packaged agent files.";
const BAD_CATALOG: &str = "The packaged provider catalogue does not match this release.";
const PROVIDERS: &[u8] = include_bytes!("../../../../bridge/openskydive_bridge/providers.json");
const CATALOG: &str = "openskydive_bridge/providers.json";
const METADATA_LIMIT: u64 = 64 * 1024;
const ASSET_LIMIT: u64 = 32 * 1024 * 1024;

fn linked(meta: &fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
    meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
}

fn directory(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|m| m.is_dir() && !linked(&m))
}

// The libraries are native x64 PE32+ images. A header check distinguishes
// obvious corruption, the wrong architecture, an executable in a DLL slot and
// a managed image, which has a CLR header in data directory 14.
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
    offset >= 64 && &pe[..6] == b"PE\0\0\x64\x86" && pe[24..26] == [0x0b, 0x02] && native && flags & 0x2002 == 0x2002
}

pub(crate) fn speech_installed(dir: &Path) -> bool {
    dir.is_absolute()
        && directory(dir)
        && crate::speech_resources::installed(dir)
        && crate::speech_resources::DLLS
            .iter()
            .all(|(path, _)| image(&dir.join(path)))
}

/// The provider list has to be the one that this program sends its pings with.
fn catalogue(dir: &Path) -> Option<()> {
    if !directory(&dir.join("openskydive_bridge")) {
        return None;
    }
    let path = dir.join(CATALOG);
    let meta = fs::symlink_metadata(&path).ok()?;
    if !meta.is_file() || linked(&meta) {
        return None;
    }
    let mut bytes = Vec::new();
    let mut file = File::open(path).ok()?.take(METADATA_LIMIT + 1);
    file.read_to_end(&mut bytes).ok()?;
    if bytes.len() > METADATA_LIMIT as usize {
        return None;
    }
    let supplied = crate::mcp_native::parse_json(&bytes)?;
    (supplied == serde_json::from_slice::<Value>(PROVIDERS).ok()?).then_some(())
}

pub(super) fn inspect(dir: &Path) -> Result<(), &'static str> {
    if !speech_installed(dir) {
        return Err(BAD_RUNTIME);
    }
    catalogue(dir).ok_or(BAD_CATALOG)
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
        bytes[151] = 0x20;
        bytes[152..154].copy_from_slice(&[0x0b, 2]);
        bytes[260] = 16;
        fs::write(path, bytes).unwrap();
        File::options().write(true).open(path).unwrap().set_len(size).unwrap();
    }

    fn fixture() -> tempfile::TempDir {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        for &(name, size) in crate::speech_resources::DLLS {
            marker(&dir.join(name), size);
        }
        fs::create_dir(dir.join("openskydive_bridge")).unwrap();
        fs::write(dir.join(CATALOG), PROVIDERS).unwrap();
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
        assert_eq!(rows[3], doctor::settings_local_model(dir, &model));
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
        fs::write(dir.join(CATALOG), b"[]").unwrap();
        assert_eq!(inspect(dir), Err(BAD_CATALOG));
        fs::write(
            dir.join(CATALOG),
            [PROVIDERS, &[b' '; METADATA_LIMIT as usize]].concat(),
        )
        .unwrap();
        assert_eq!(inspect(dir), Err(BAD_CATALOG));
        fs::remove_file(dir.join(CATALOG)).unwrap();
        assert_eq!(inspect(dir), Err(BAD_CATALOG));
    }

    #[test]
    fn missing_or_invalid_native_images_fail_without_loading_code() {
        let temp = fixture();
        let dir = temp.path();
        for &(name, size) in crate::speech_resources::DLLS {
            let file = dir.join(name);
            fs::remove_file(&file).unwrap();
            assert_eq!(inspect(dir), Err(BAD_RUNTIME));
            assert!(!speech_installed(dir));
            File::create(&file).unwrap().set_len(size).unwrap();
            assert_eq!(inspect(dir), Err(BAD_RUNTIME));
            marker(&file, size);
            assert_eq!(inspect(dir), Ok(()));
            let original = fs::read(&file).unwrap();
            for (offset, value) in [(60, 0), (63, 255), (132, 0), (151, 0), (152, 0), (376, 1), (380, 72)] {
                let mut changed = original.clone();
                changed[offset] = value;
                fs::write(&file, changed).unwrap();
                assert_eq!(inspect(dir), Err(BAD_RUNTIME));
            }
            fs::write(&file, original).unwrap();
        }
        assert_eq!(inspect(dir), Ok(()));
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
            "openskydive_bridge/vayun_speech.dll",
            "openskydive_bridge/vayun_vision.dll",
            "windows-driver/manifest.json",
        ] {
            let path = dir.join(file);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, b"left over").unwrap();
        }
        assert_eq!(inspect(dir), Ok(()));
        assert!(speech_installed(dir));
        // They cannot stand in for a missing file of this version either.
        fs::remove_file(dir.join(crate::speech_resources::DLLS[0].0)).unwrap();
        assert_eq!(inspect(dir), Err(BAD_RUNTIME));
    }

    /// Moves what stands at `path` and leaves a link to it. False if the system made none.
    fn put_behind_a_link(path: &Path, original: &Path) -> bool {
        use std::process::{Command, Stdio};
        let folder = path.is_dir();
        fs::rename(path, original).unwrap();
        if folder {
            // A junction needs no right of its own, unlike a symbolic link.
            let _ = Command::new(std::env::var_os("COMSPEC").unwrap())
                .args(["/d", "/c", "mklink", "/J"])
                .args([path, original])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        } else {
            let _ = std::os::windows::fs::symlink_file(original, path);
        }
        fs::symlink_metadata(path).is_ok_and(|meta| linked(&meta))
    }

    #[test]
    fn valid_contents_through_links_are_not_a_package() {
        let temp = fixture();
        let dir = temp.path();
        let original = dir.join("original");
        let library = crate::speech_resources::DLLS[0].0;
        for (name, refusal) in [
            ("windows-speech", BAD_RUNTIME),
            ("windows-speech/lib", BAD_RUNTIME),
            (library, BAD_RUNTIME),
            ("openskydive_bridge", BAD_CATALOG),
            (CATALOG, BAD_CATALOG),
        ] {
            // cmd takes a slash for an option.
            let path: std::path::PathBuf = dir.join(name).components().collect();
            if put_behind_a_link(&path, &original) {
                assert!(path.exists(), "{name}: the link leads nowhere");
                assert_eq!(inspect(dir), Err(refusal), "{name}");
                let _ = fs::remove_dir(&path).or_else(|_| fs::remove_file(&path));
            } else {
                // Windows makes a junction for everyone. Only a link to a file needs a right.
                assert!(
                    original.is_file() || crate::desktop_driver::testbed::wine(),
                    "{name}: no link"
                );
                eprintln!("Not checked: {name} behind a link. This system or account makes none.");
            }
            fs::rename(&original, &path).unwrap();
            assert_eq!(inspect(dir), Ok(()));
        }
    }
}
