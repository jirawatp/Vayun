//! Inspect only known relative paths. Manifest entries are data, never
//! filenames to open. This checks package consistency, not authenticity.
use super::super::packaged::{DRIVER, FILES, PACKAGES};
use ring::digest::{digest, Context, SHA256};
use serde_json::Value;
use std::fs::{self, File};
use std::io::Read;
use std::path::Path;

const BAD_RUNTIME: &str = "Missing or unreadable packaged agent files.";
const BAD_DRIVER: &str = "The Windows driver package is incomplete or does not match its manifest.";
const BAD_CATALOG: &str = "The packaged provider catalogue does not match this release.";
const PROVIDERS: &[u8] = include_bytes!("../../../../bridge/openskydive_bridge/providers.json");
const SITE: &str = "runtime/Lib/site-packages";
const DRIVER_PATH: &str = "os_adapter/windows/.build";
const METADATA_LIMIT: u64 = 64 * 1024;
const ASSET_LIMIT: u64 = 32 * 1024 * 1024;

// Entry points exercised by the doctor and bundle checks. The regular
// doctor additionally resolves imports, symbols and platform dependencies.
const BRIDGE: &[&str] = &[
    "openskydive_bridge/__main__.py",
    "openskydive_bridge/jiuwen_agent.py",
    "openskydive_bridge/model_config.py",
    "openskydive_bridge/real_agent.py",
    "openskydive_bridge/driver.py",
    "openskydive_bridge/local_words.py",
    "openskydive_bridge/screen_stream.py",
    "openskydive_bridge/pixel_types.py",
    "openskydive_bridge/pixels.py",
    "openskydive_bridge/same_control.py",
    "openskydive_bridge/vayun_vision.dll",
];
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
    "sherpa_onnx/__init__.py",
    "certifi/__init__.py",
    "websockets/__init__.py",
    "opencc/__init__.py",
];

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

fn sha256(hash: ring::digest::Digest) -> String {
    use std::fmt::Write;
    let mut hex = String::with_capacity(64);
    for byte in hash.as_ref() {
        write!(hex, "{byte:02x}").expect("writing to a string");
    }
    hex
}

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

fn driver(root: &Path) -> Option<()> {
    if root.join("backend-status.json").try_exists().ok()? {
        return None;
    }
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
        let relative = format!("{DRIVER_PATH}/{file}");
        let expected = manifest[&relative].as_str()?;
        if backend["files"][&relative]["sha256"] != expected || asset_hash(&root.join(relative))? != expected {
            return None;
        }
    }
    Some(())
}

fn present(root: &Path, files: &[&str]) -> bool {
    files.iter().all(|name| {
        fs::symlink_metadata(root.join(name))
            .is_ok_and(|m| m.is_file() && (m.len() > 0 || name.ends_with("/__init__.py")))
    })
}

pub(super) fn inspect(dir: &Path) -> Result<(), &'static str> {
    bridge(dir)?;
    let site = dir.join(SITE);
    driver(&site.join("computer_use/_resources")).ok_or(BAD_DRIVER)?;
    if !present(&site, PACKAGES) || !present(&site, EXTRA) {
        return Err(BAD_RUNTIME);
    }
    Ok(())
}

// Import discovery skips __main__ and cannot catch a well-formed but
// mismatched provider list. Compare it to the list used for native pings.
pub(super) fn bridge(dir: &Path) -> Result<(), &'static str> {
    if !dir.is_absolute() || !present(dir, FILES) || !present(dir, BRIDGE) {
        return Err(BAD_RUNTIME);
    }
    let catalogue = metadata(&dir.join("openskydive_bridge/providers.json")).ok_or(BAD_CATALOG)?;
    let supplied = crate::mcp_native::parse_json(&catalogue).ok_or(BAD_CATALOG)?;
    if supplied != serde_json::from_slice::<Value>(PROVIDERS).map_err(|_| BAD_CATALOG)? {
        return Err(BAD_CATALOG);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn put(path: &Path, bytes: &[u8]) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, bytes).unwrap();
    }

    fn fixture() -> tempfile::TempDir {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path();
        let site = dir.join(SITE);
        let assets = site.join("computer_use/_resources");
        for (folder, files) in [
            (dir, FILES),
            (dir, BRIDGE),
            (site.as_path(), PACKAGES),
            (site.as_path(), EXTRA),
        ] {
            for name in files {
                put(&folder.join(name), b"marker");
            }
        }
        put(&dir.join("openskydive_bridge/providers.json"), PROVIDERS);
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
        root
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
        ] {
            assert!(!dir.join("openskydive_bridge").join(name).exists());
        }
        assert_eq!(inspect(dir), Ok(()));
        let assets = dir.join(SITE).join("computer_use/_resources");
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
