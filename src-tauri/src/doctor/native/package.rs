//! Inspect only known relative paths. Manifest entries are data, never
//! filenames to open. This checks package consistency, not authenticity.
#[cfg(any(test, not(feature = "native-runtime")))]
use super::super::packaged::{FILES, PACKAGES};
#[cfg(all(windows, feature = "native-runtime"))]
mod windows;
#[cfg(all(windows, feature = "native-runtime"))]
pub(super) use self::windows::inspect as native_files;
#[cfg(all(windows, feature = "native-runtime"))]
pub(crate) use self::windows::speech_installed;
#[cfg(any(test, not(feature = "native-runtime")))]
use crate::native_agent::WINDOWS_DRIVER_BUILD;
#[cfg(any(test, not(feature = "native-runtime")))]
use ring::digest::{digest, Context, SHA256};
use serde_json::Value;
use std::fs::{self, File};
use std::io::Read;
use std::path::Path;

const BAD_RUNTIME: &str = "Missing or unreadable packaged agent files.";
#[cfg(any(test, not(feature = "native-runtime")))]
const BAD_DRIVER: &str = "The Windows driver package is incomplete or does not match its manifest.";
const BAD_CATALOG: &str = "The packaged provider catalogue does not match this release.";
const PROVIDERS: &[u8] = include_bytes!("../../../../bridge/openskydive_bridge/providers.json");
#[cfg(any(test, not(feature = "native-runtime")))]
const DRIVER: &[&str] = &[
    "computer-use-driver.exe",
    "computer-use-capture.exe",
    "computer-use-child-session.exe",
    "Interop.NativeUIA.dll",
];
#[cfg(any(test, not(feature = "native-runtime")))]
const SITE: &str = "runtime/Lib/site-packages";
const METADATA_LIMIT: u64 = 64 * 1024;
const ASSET_LIMIT: u64 = 32 * 1024 * 1024;

// Entry points exercised by the doctor and bundle checks. The regular
// doctor additionally resolves imports, symbols and platform dependencies.
#[cfg(any(test, not(feature = "native-runtime")))]
const BRIDGE: &[&str] = &[
    "openskydive_bridge/__main__.py",
    "openskydive_bridge/jiuwen_agent.py",
    "openskydive_bridge/model_config.py",
    "openskydive_bridge/real_agent.py",
    "openskydive_bridge/driver.py",
    "openskydive_bridge/local_words.py",
    "openskydive_bridge/speech_detect.py",
    "openskydive_bridge/voice_decide.py",
    "openskydive_bridge/voice_numbers.py",
    "openskydive_bridge/vayun_speech.dll",
    "openskydive_bridge/screen_stream.py",
    "openskydive_bridge/pixel_types.py",
    "openskydive_bridge/pixels.py",
    "openskydive_bridge/same_control.py",
    "openskydive_bridge/vayun_vision.dll",
];
#[cfg(any(test, not(feature = "native-runtime")))]
const EXTRA: &[&str] = &[
    "openjiuwen/core/context_engine/schema/config.py",
    "openjiuwen/core/single_agent/__init__.py",
    "openjiuwen/core/foundation/llm/__init__.py",
    "openjiuwen/harness/factory.py",
    "computer_use/interaction/read/accessibility/_ax_read.pyd",
    "mcp/__init__.py",
    "win32/win32api.pyd",
    "win32/win32file.pyd",
    "win32/win32job.pyd",
    "win32/lib/pywintypes.py",
    "certifi/__init__.py",
];
#[cfg(any(test, not(feature = "native-runtime")))]
const VOICE_PACKAGES: &[&str] = &["numpy/__init__.py", "websockets/__init__.py"];

fn metadata(path: &Path) -> Option<Vec<u8>> {
    if !path.is_file() {
        return None;
    }
    let mut bytes = Vec::new();
    File::open(path)
        .ok()?
        .take(METADATA_LIMIT + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    (bytes.len() <= METADATA_LIMIT as usize).then_some(bytes)
}

#[cfg(any(test, not(feature = "native-runtime")))]
fn sha256(hash: ring::digest::Digest) -> String {
    use std::fmt::Write;
    let mut hex = String::with_capacity(64);
    for byte in hash.as_ref() {
        write!(hex, "{byte:02x}").expect("writing to a string");
    }
    hex
}

#[cfg(any(test, not(feature = "native-runtime")))]
fn asset_hash(path: &Path) -> Option<String> {
    let metadata = fs::symlink_metadata(path).ok()?;
    if !metadata.is_file() || !(1..=ASSET_LIMIT).contains(&metadata.len()) {
        return None;
    }
    let mut context = Context::new(&SHA256);
    let mut stream = File::open(path).ok()?.take(metadata.len() + 1);
    let mut buffer = [0u8; 16 * 1024];
    loop {
        let n = stream.read(&mut buffer).ok()?;
        if n == 0 {
            break;
        }
        context.update(&buffer[..n]);
    }
    (stream.limit() == 1).then(|| sha256(context.finish()))
}

fn linked(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
    }
    #[cfg(not(windows))]
    meta.is_symlink()
}

#[cfg(any(test, not(feature = "native-runtime")))]
// Only one named subdirectory can continue the chain. Return whether it
// exists, rejecting unexpected files (including backend-status.json),
// junctions and links before descending or opening any of the assets.
fn folder(path: &Path, files: &[&str], child: Option<&str>) -> Option<bool> {
    let mut count = 0;
    let mut found = false;
    for entry in fs::read_dir(path).ok()? {
        let entry = entry.ok()?;
        let name = entry.file_name();
        let name = name.to_str()?;
        let meta = entry.metadata().ok()?;
        if linked(&meta) {
            return None;
        }
        // Windows or the graphics driver can put caches under a helper's
        // working directory. Never read them or accept a file or link here.
        if child.is_none() && meta.is_dir() && matches!(name, "%SystemDrive%" | "NVIDIA Corporation") {
            continue;
        }
        if Some(name) == child && meta.is_dir() {
            found = true;
        } else if files.contains(&name) && meta.is_file() && (1..=ASSET_LIMIT).contains(&meta.len()) {
            count += 1;
        } else {
            return None;
        }
    }
    (count == files.len()).then_some(found)
}

#[cfg(any(test, not(feature = "native-runtime")))]
// Upgrades remove just the old files. Empty prefixes of the former wheel
// hierarchy may remain, but no second backend can coexist with this one.
fn layout(root: &Path, chain: &str, retired: bool) -> Option<()> {
    match fs::symlink_metadata(root) {
        Err(e) if retired && e.kind() == std::io::ErrorKind::NotFound => return Some(()),
        Ok(meta) if meta.is_dir() && !linked(&meta) => {}
        _ => return None,
    }
    let mut path = root.to_owned();
    let mut files: &[&str] = if retired {
        &[]
    } else {
        &["backend.json", "manifest.json"]
    };
    for child in chain.split('/') {
        if !folder(&path, files, Some(child))? {
            return retired.then_some(());
        }
        files = &[];
        path.push(child);
    }
    folder(&path, if retired { &[] } else { DRIVER }, None)?;
    Some(())
}

#[cfg(any(test, not(feature = "native-runtime")))]
#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::doctor) enum DriverCheck {
    // Settings answers only a model availability question. Check the
    // manifest pair without reading every executable on a status refresh.
    #[cfg(any(test, not(feature = "native-runtime")))]
    Manifest,
    Contents,
}

#[cfg(any(test, not(feature = "native-runtime")))]
pub(in crate::doctor) fn driver(dir: &Path, check: DriverCheck) -> Option<()> {
    if !dir.is_absolute() {
        return None;
    }
    let (_, chain) = WINDOWS_DRIVER_BUILD.split_once('/')?;
    layout(&dir.join(SITE).join("computer_use/_resources"), chain, true)?;
    standalone(dir, check)
}

#[cfg(any(test, not(feature = "native-runtime")))]
pub(super) fn standalone(dir: &Path, check: DriverCheck) -> Option<()> {
    if !dir.is_absolute() {
        return None;
    }
    let (name, chain) = WINDOWS_DRIVER_BUILD.split_once('/')?;
    let root = dir.join(name);
    let build = dir.join(WINDOWS_DRIVER_BUILD);
    layout(&root, chain, false)?;
    let meta = metadata(&root.join("backend.json"))?;
    let backend = crate::mcp_native::parse_json(&meta)?;
    let manifest = crate::mcp_native::parse_json(&metadata(&root.join("manifest.json"))?)?;
    if backend["format"] != 1
        || backend["protocol"] != 6
        || backend["target"] != "windows-x86_64"
        || backend["files"].as_object()?.len() != DRIVER.len()
        || manifest.as_object()?.len() != DRIVER.len() + 1
        || manifest["backend.json"] != sha256(digest(&SHA256, &meta))
    {
        return None;
    }
    for file in DRIVER {
        let relative = format!("{chain}/{file}");
        let expected = manifest[&relative].as_str()?;
        if expected.len() != 64
            || !expected
                .bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
            || backend["files"][&relative]["sha256"] != expected
            || (check == DriverCheck::Contents && asset_hash(&build.join(file))? != expected)
        {
            return None;
        }
    }
    Some(())
}

#[cfg(any(test, not(feature = "native-runtime")))]
fn present(root: &Path, files: &[&str]) -> bool {
    files.iter().all(|name| {
        fs::symlink_metadata(root.join(name))
            .is_ok_and(|m| m.is_file() && !linked(&m) && (m.len() > 0 || name.ends_with("/__init__.py")))
    })
}

#[cfg(any(test, not(feature = "native-runtime")))]
pub(super) fn inspect(dir: &Path) -> Result<(), &'static str> {
    bridge(dir)?;
    let site = dir.join(SITE);
    driver(dir, DriverCheck::Contents).ok_or(BAD_DRIVER)?;
    if !present(&site, PACKAGES) || !present(&site, EXTRA) {
        return Err(BAD_RUNTIME);
    }
    Ok(())
}

// Import discovery skips __main__ and cannot catch a well-formed but
// mismatched provider list. Compare it to the list used for native pings.
#[cfg(any(test, not(feature = "native-runtime")))]
pub(super) fn bridge(dir: &Path) -> Result<(), &'static str> {
    if !dir.is_absolute() || !present(dir, FILES) || !present(dir, BRIDGE) {
        return Err(BAD_RUNTIME);
    }
    // Importing the lightweight adapters need not load the native backend.
    let site = dir.join(SITE);
    if !present(&site, VOICE_PACKAGES) || !crate::speech_resources::installed(dir) {
        return Err(BAD_RUNTIME);
    }
    catalogue(dir)
}

fn catalogue(dir: &Path) -> Result<(), &'static str> {
    let catalogue = metadata(&dir.join("openskydive_bridge/providers.json")).ok_or(BAD_CATALOG)?;
    let supplied = crate::mcp_native::parse_json(&catalogue).ok_or(BAD_CATALOG)?;
    if supplied != serde_json::from_slice::<Value>(PROVIDERS).map_err(|_| BAD_CATALOG)? {
        return Err(BAD_CATALOG);
    }
    Ok(())
}

#[cfg(test)]
pub(in crate::doctor) mod tests {
    use super::*;
    use serde_json::json;

    const DRIVER_ROOT: &str = "windows-driver";
    const DRIVER_PATH: &str = "os_adapter/windows/.build";

    fn put(path: &Path, bytes: &[u8]) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, bytes).unwrap();
    }

    fn fixture() -> tempfile::TempDir {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path();
        let site = dir.join(SITE);
        for (folder, files) in [
            (dir, FILES),
            (dir, BRIDGE),
            (site.as_path(), PACKAGES),
            (site.as_path(), EXTRA),
            (site.as_path(), VOICE_PACKAGES),
        ] {
            for name in files {
                put(&folder.join(name), b"marker");
            }
        }
        for &(name, bytes) in crate::speech_resources::DLLS {
            let path = dir.join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            File::create(path).unwrap().set_len(bytes).unwrap();
        }
        put(&dir.join("openskydive_bridge/providers.json"), PROVIDERS);
        put_driver(dir);
        root
    }

    pub(in crate::doctor) fn put_driver(dir: &Path) {
        let assets = dir.join(DRIVER_ROOT);
        let mut manifest = json!({});
        let mut files = json!({});
        for name in DRIVER {
            let path = format!("{DRIVER_PATH}/{name}");
            put(&assets.join(&path), b"fixture only");
            let hash = sha256(digest(&SHA256, b"fixture only"));
            manifest[&path] = json!(hash);
            files[&path] = json!({"sha256":hash});
        }
        let meta = json!({"format":1,"protocol":6,"target":"windows-x86_64","files":files}).to_string();
        put(&assets.join("backend.json"), meta.as_bytes());
        manifest["backend.json"] = json!(sha256(digest(&SHA256, meta.as_bytes())));
        put(&assets.join("manifest.json"), manifest.to_string().as_bytes());
    }

    #[test]
    fn import_probe_also_needs_the_agent_entry_and_identical_provider_table() {
        let tmp = fixture();
        let dir = tmp.path();
        assert_eq!(bridge(dir), Ok(()));
        put(&dir.join("openskydive_bridge/providers.json"), b"[]");
        assert_eq!(bridge(dir), Err(BAD_CATALOG));
        put(&dir.join("openskydive_bridge/providers.json"), PROVIDERS);
        fs::remove_file(dir.join("openskydive_bridge/__main__.py")).unwrap();
        assert_eq!(bridge(dir), Err(BAD_RUNTIME));
    }

    #[test]
    fn both_package_checks_require_the_windows_vision_adapters_and_their_library() {
        let tmp = fixture();
        let dir = tmp.path();
        assert_eq!(inspect(dir), Ok(()));
        for name in ["pixel_types.py", "pixels.py", "same_control.py", "vayun_vision.dll"] {
            let path = dir.join("openskydive_bridge").join(name);
            fs::remove_file(&path).unwrap();
            assert_eq!(bridge(dir), Err(BAD_RUNTIME));
            assert_eq!(inspect(dir), Err(BAD_RUNTIME));
            put(&path, b"");
            assert_eq!(bridge(dir), Err(BAD_RUNTIME));
            put(&path, b"marker");
        }
        assert_eq!(inspect(dir), Ok(()));
    }

    #[test]
    fn both_doctor_paths_require_native_speech_without_sherpa_or_opencc_python_modules() {
        let tmp = fixture();
        let dir = tmp.path();
        let site = dir.join(SITE);
        let binding = site.join("sherpa_onnx/__init__.py");
        assert!(!binding.exists());
        assert!(!site.join("opencc/__init__.py").exists());
        assert_eq!(bridge(dir), Ok(()));
        assert_eq!(inspect(dir), Ok(()));
        put(&binding, b"stale Python package");
        // A previous install's matching DLLs cannot supply the native tree.
        for &(name, size) in crate::speech_resources::DLLS {
            let old = site.join("sherpa_onnx/lib").join(Path::new(name).file_name().unwrap());
            put(&old, b"");
            File::create(old).unwrap().set_len(size).unwrap();
        }
        let adapters = [
            "local_words.py",
            "speech_detect.py",
            "voice_numbers.py",
            "voice_decide.py",
            "vayun_speech.dll",
        ]
        .map(|name| (dir.join("openskydive_bridge").join(name), 1));
        for (path, bytes) in adapters.into_iter().chain(
            crate::speech_resources::DLLS
                .iter()
                .map(|&(name, n)| (dir.join(name), n)),
        ) {
            fs::remove_file(&path).unwrap();
            assert_eq!(bridge(dir), Err(BAD_RUNTIME));
            assert_eq!(inspect(dir), Err(BAD_RUNTIME));
            File::create(&path).unwrap().set_len(bytes - 1).unwrap();
            assert_eq!(bridge(dir), Err(BAD_RUNTIME));
            assert_eq!(inspect(dir), Err(BAD_RUNTIME));
            File::create(&path).unwrap().set_len(bytes).unwrap();
            assert_eq!(bridge(dir), Ok(()));
        }
        for name in ["numpy", "websockets"] {
            let marker = site.join(name).join("__init__.py");
            fs::remove_file(&marker).unwrap();
            assert_eq!(bridge(dir), Err(BAD_RUNTIME));
            assert_eq!(inspect(dir), Err(BAD_RUNTIME));
            put(&marker, b"");
        }
        assert_eq!(inspect(dir), Ok(()));
    }

    #[test]
    fn standalone_driver_verification_requires_no_interpreter_or_python_packages() {
        use crate::doctor::verify_driver;
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        assert!(!verify_driver(dir));
        put_driver(dir);
        assert!(!dir.join("runtime").exists());
        assert!(verify_driver(dir));
        let binary = dir.join(WINDOWS_DRIVER_BUILD).join(DRIVER[0]);
        put(&binary, b"changed data");
        assert!(!verify_driver(dir));
        put(&binary, b"fixture only");
        let old = dir.join(SITE).join("computer_use/_resources");
        fs::create_dir_all(old.join(DRIVER_PATH)).unwrap();
        assert!(verify_driver(dir));
        put(&old.join("backend.json"), b"{}");
        assert_eq!(driver(dir, DriverCheck::Contents), None);
        #[cfg(not(all(windows, feature = "native-runtime")))]
        assert!(!verify_driver(dir));
    }

    #[test]
    fn matching_hashes_do_not_allow_an_incompatible_backend() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        put_driver(dir);
        let root = dir.join(DRIVER_ROOT);
        let backend = root.join("backend.json");
        let manifest = root.join("manifest.json");
        let original: Value = serde_json::from_slice(&fs::read(&backend).unwrap()).unwrap();
        let mut hashes: Value = serde_json::from_slice(&fs::read(&manifest).unwrap()).unwrap();
        for (field, invalid) in [
            ("format", json!(2)),
            ("protocol", json!(5)),
            ("target", json!("windows-arm64")),
        ] {
            let mut changed = original.clone();
            changed[field] = invalid;
            let bytes = serde_json::to_vec(&changed).unwrap();
            hashes["backend.json"] = json!(sha256(digest(&SHA256, &bytes)));
            put(&backend, &bytes);
            put(&manifest, hashes.to_string().as_bytes());
            assert_eq!(driver(dir, DriverCheck::Manifest), None);
            assert!(!crate::doctor::verify_driver(dir));
        }
    }

    #[test]
    fn upgrades_allow_only_empty_prefixes_of_the_old_driver_layout() {
        let tmp = fixture();
        let dir = tmp.path();
        let old = dir.join(SITE).join("computer_use/_resources");
        let mut path = old.clone();
        for child in ["", "os_adapter", "windows", ".build"] {
            path.push(child);
            fs::create_dir_all(&path).unwrap();
            assert_eq!(inspect(dir), Ok(()));
            fs::create_dir(path.join("unexpected")).unwrap();
            assert_eq!(inspect(dir), Err(BAD_DRIVER));
            fs::remove_dir(path.join("unexpected")).unwrap();
        }
        for file in ["backend.json", "manifest.json", "backend-status.json"]
            .iter()
            .map(|f| old.join(f))
            .chain(DRIVER.iter().map(|f| path.join(f)))
        {
            put(&file, b"");
            assert_eq!(inspect(dir), Err(BAD_DRIVER));
            fs::remove_file(file).unwrap();
        }
        assert_eq!(inspect(dir), Ok(()));
    }

    #[test]
    fn system_cache_directories_in_the_working_directory_are_never_driver_assets() {
        let tmp = fixture();
        let dir = tmp.path();
        for root in [dir.join(DRIVER_ROOT), dir.join(SITE).join("computer_use/_resources")] {
            for name in ["%SystemDrive%", "NVIDIA Corporation"] {
                let path = root.join(DRIVER_PATH).join(name);
                put(&path.join("cache.db"), b"cached");
                assert_eq!(inspect(dir), Ok(()));
                fs::remove_file(path.join("cache.db")).unwrap();
                fs::remove_dir(&path).unwrap();
                put(&path, b"unexpected file");
                assert_eq!(inspect(dir), Err(BAD_DRIVER));
                fs::remove_file(&path).unwrap();
            }
        }
    }

    #[test]
    fn driver_requires_only_the_six_declared_files_even_when_both_manifests_agree() {
        let tmp = fixture();
        let dir = tmp.path();
        let root = dir.join(DRIVER_ROOT);
        let build = root.join(DRIVER_PATH);
        for file in [
            root.join("extra.txt"),
            root.join("os_adapter/other"),
            build.join("extra.dll"),
        ] {
            put(&file, b"unexpected");
            assert_eq!(inspect(dir), Err(BAD_DRIVER));
            fs::remove_file(file).unwrap();
        }
        for file in [root.join("backend.json"), root.join("manifest.json")]
            .into_iter()
            .chain(DRIVER.iter().map(|f| build.join(f)))
        {
            let original = fs::read(&file).unwrap();
            fs::remove_file(&file).unwrap();
            assert_eq!(inspect(dir), Err(BAD_DRIVER));
            put(&file, b"");
            assert_eq!(inspect(dir), Err(BAD_DRIVER));
            put(&file, b"changed");
            assert_eq!(inspect(dir), Err(BAD_DRIVER));
            put(&file, &original);
        }
        assert_eq!(inspect(dir), Ok(()));
    }

    #[cfg(unix)]
    #[test]
    fn valid_contents_through_links_are_not_a_package() {
        use std::os::unix::fs::symlink;
        let tmp = fixture();
        let dir = tmp.path();
        let root = dir.join(DRIVER_ROOT);
        let original = dir.join("original");
        for path in [
            root.join("backend.json"),
            root.join(DRIVER_PATH).join(DRIVER[0]),
            root.join("os_adapter"),
            root,
        ] {
            fs::rename(&path, &original).unwrap();
            symlink(&original, &path).unwrap();
            assert_eq!(inspect(dir), Err(BAD_DRIVER));
            fs::remove_file(&path).unwrap();
            fs::rename(&original, &path).unwrap();
        }
        fs::create_dir(&original).unwrap();
        symlink(&original, dir.join(SITE).join("computer_use/_resources")).unwrap();
        assert_eq!(inspect(dir), Err(BAD_DRIVER));
    }

    #[test]
    fn package_check_detects_mismatches_without_launching_an_interpreter_or_driver() {
        let tmp = fixture();
        let dir = tmp.path();
        for name in [
            "running_apps.py",
            "voice_models.py",
            "x11.py",
            "gui_actor_mlx.py",
            "doctor.py",
            "textedit_save.py",
            "shell_ui.py",
            "screen_text.py",
            "appearance.py",
            "color_block.py",
            "region_guard.py",
            "voice_overlap.py",
        ] {
            assert!(!dir.join("openskydive_bridge").join(name).exists());
        }
        assert_eq!(inspect(dir), Ok(()));
        let assets = dir.join(DRIVER_ROOT);
        let sentinel = assets.join("backend-status.json");
        put(&sentinel, b"{}");
        assert_eq!(inspect(dir), Err(BAD_DRIVER));
        fs::remove_file(sentinel).unwrap();
        put(&assets.join(DRIVER_PATH).join(DRIVER[0]), b"changed");
        assert_eq!(inspect(dir), Err(BAD_DRIVER));
        put(&assets.join(DRIVER_PATH).join(DRIVER[0]), b"fixture only");
        put(&dir.join("openskydive_bridge/providers.json"), b"[]");
        assert_eq!(inspect(dir), Err(BAD_CATALOG));
        fs::remove_file(dir.join(FILES[0])).unwrap();
        assert_eq!(inspect(dir), Err(BAD_RUNTIME));
    }
}
