//! Static Windows packaging checks. No build tool, interpreter or app is started.
//! VAYUN_TEST_NATIVE_RUNTIME selects a finished candidate by folder name only.
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File, Metadata};
use std::io::Read;
use std::path::{Path, PathBuf};

const MAX_FILE: u64 = 64 * 1024 * 1024;
const NOTICES: &str = "THIRD_PARTY_LICENSES.txt";
const PACKAGER: &str = "scripts/build-windows-native-runtime.ps1";
type Resources = BTreeMap<String, String>;

fn plain(meta: &Metadata) {
    assert!(!meta.is_symlink(), "redirected path");
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        // Reparse points, offline files and recall-on-access placeholders.
        assert_eq!(meta.file_attributes() & 0x0044_1400, 0);
    }
}

#[cfg(windows)]
fn single_link(file: &File) {
    use std::ffi::c_void;
    use std::os::windows::io::AsRawHandle;

    // MetadataExt::number_of_links is not available on older stable toolchains.
    #[repr(C)]
    #[derive(Default)]
    struct StandardInfo {
        allocation: i64,
        size: i64,
        links: u32,
        deleting: u8,
        directory: u8,
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetFileInformationByHandleEx(
            file: *mut c_void,
            class: i32,
            info: *mut StandardInfo,
            bytes: u32,
        ) -> i32;
    }
    let mut info = StandardInfo::default();
    // SAFETY: FileStandardInfo (1) writes this fixed-size FILE_STANDARD_INFO.
    // The open file and output buffer both outlive this synchronous call.
    let ok = unsafe {
        GetFileInformationByHandleEx(
            file.as_raw_handle(),
            1,
            &mut info,
            std::mem::size_of::<StandardInfo>() as u32,
        )
    };
    assert_ne!(ok, 0, "cannot check Windows link count");
    assert_eq!((info.links, info.deleting, info.directory), (1, 0, 0));
}

#[cfg(unix)]
fn single_link(file: &File) {
    use std::os::unix::fs::MetadataExt;
    assert_eq!(file.metadata().unwrap().nlink(), 1);
}

fn safe_path(path: &str) -> bool {
    path.bytes()
        .all(|b| b.is_ascii_alphanumeric() || b"_./-".contains(&b))
        && path
            .split('/')
            .all(|part| !part.is_empty() && !part.ends_with('.') && !matches!(part, "." | ".."))
}

// Validate each ancestor before reading anything below it. Never canonicalize
// a candidate or a source through a junction and then trust its new location.
fn checked(relative: &str, directory: bool) -> PathBuf {
    assert!(safe_path(relative), "expected a relative checkout path");
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap();
    let path = root.join(relative);
    let mut ancestors = path.ancestors().collect::<Vec<_>>();
    ancestors.reverse();
    for part in ancestors {
        let meta = fs::symlink_metadata(part).unwrap();
        plain(&meta);
        if part == path && !directory {
            assert!(meta.is_file());
        } else {
            assert!(meta.is_dir());
        }
    }
    path
}

fn open(relative: &str, limit: u64) -> impl Read {
    let mut options = File::options();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.share_mode(1).custom_flags(0x0020_0000); // FILE_FLAG_OPEN_REPARSE_POINT
    }
    let file = options.open(checked(relative, false)).unwrap();
    let meta = file.metadata().unwrap();
    plain(&meta);
    assert!(meta.is_file() && (1..=limit).contains(&meta.len()));
    // Only the original Cargo outputs can share a link with release/deps.
    // Every copied DLL, executable, receipt and notice must be standalone.
    if !matches!(
        relative,
        "build/speech/release/vayun_speech.dll" | "build/vision/release/vayun_vision.dll"
    ) {
        single_link(&file);
    }
    file.take(limit + 1)
}

fn text(relative: &str, limit: u64) -> String {
    let mut contents = String::new();
    open(relative, limit).read_to_string(&mut contents).unwrap();
    assert!((1..=limit).contains(&(contents.len() as u64)));
    contents
}

fn digest(relative: &str) -> String {
    let mut file = open(relative, MAX_FILE);
    let mut hash = Sha256::new();
    let mut buffer = [0; 32 * 1024];
    let mut length = 0;
    loop {
        let n = file.read(&mut buffer).unwrap();
        if n == 0 {
            break;
        }
        length += n as u64;
        hash.update(&buffer[..n]);
    }
    assert!((1..=MAX_FILE).contains(&length));
    format!("{:x}", hash.finalize())
}

fn config(group: &str) -> Value {
    serde_json::from_str(&text(
        &format!("src-tauri/tauri{group}.conf.json"),
        1024 * 1024,
    ))
    .unwrap()
}

fn merge(base: &mut Value, patch: Value) {
    let Value::Object(entries) = patch else {
        *base = patch;
        return;
    };
    if !base.is_object() {
        *base = json!({});
    }
    let base = base.as_object_mut().unwrap();
    for (key, value) in entries {
        if value.is_null() {
            base.remove(&key);
        } else {
            merge(base.entry(key).or_insert(Value::Null), value);
        }
    }
}

fn ordered(mut script: &str, required: &[&str]) {
    for &marker in required {
        script = script.split_once(marker).expect(marker).1;
    }
}

#[test]
fn overlay_clears_both_tauri_lists_before_the_build() {
    // macOS and Linux ship every bridge module. The Windows map drops them.
    let mut platform = config("");
    let modules = "../bridge/openskydive_bridge/*.py";
    assert_eq!(
        platform["bundle"]["resources"][modules],
        "bridge/openskydive_bridge/"
    );
    merge(&mut platform, config(".windows"));
    let provider = "bridge/openskydive_bridge/providers.json";
    assert_eq!(
        platform["bundle"]["resources"],
        json!({format!("../{provider}"): provider})
    );
    merge(&mut platform, config(".native-runtime"));
    let bundle = &platform["bundle"];
    assert_eq!(bundle["active"], false);
    assert_eq!(bundle["resources"], json!([]));
    assert_eq!(bundle["externalBin"], json!([]));
    assert_eq!(
        bundle["windows"]["webviewInstallMode"],
        json!({"type":"skip"})
    );
    assert!(bundle["windows"].get("nsis").is_none());
    let script = text(PACKAGER, 1024 * 1024);
    ordered(
        &script,
        &[
            "src-tauri/tauri.native-runtime.conf.json",
            "$env:TAURI_CONFIG = $ConfigText",
            "cargo build",
            "$env:TAURI_CONFIG = $ConfigBefore",
        ],
    );
}

fn resource_path(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    // The last names are the retired C# driver and its helpers.
    safe_path(path)
        && ![
            "python",
            "windows-driver",
            "computer-use-",
            "nativeuia",
            "screen-stream",
        ]
        .iter()
        .any(|name| lower.contains(name))
        && !lower
            .split('/')
            .any(|p| matches!(p, "runtime" | ".venv" | "__pycache__"))
        && !lower
            .rsplit_once('.')
            .is_some_and(|(_, ext)| ext.starts_with("py") || matches!(ext, "zip" | "cs"))
        && !lower.ends_with(".exe.config")
}

// An x64 PE32+ image without a CLR header. The offsets are fixed for PE32+.
fn native_image(bytes: &[u8]) -> bool {
    let word = |at: usize| u16::from_le_bytes([bytes[at], bytes[at + 1]]);
    let long = |at: usize| u32::from(word(at)) | u32::from(word(at + 2)) << 16;
    if bytes.len() < 512 || &bytes[..2] != b"MZ" {
        return false;
    }
    let pe = long(60) as usize;
    if pe > bytes.len() - 256 || &bytes[pe..pe + 4] != b"PE\0\0" {
        return false;
    }
    let directories = long(pe + 132);
    word(pe + 4) == 0x8664
        && word(pe + 24) == 0x20b
        && (directories <= 14 || (long(pe + 248), long(pe + 252)) == (0, 0))
}

fn resources() -> Resources {
    let provider = "bridge/openskydive_bridge/providers.json";
    let mut expected = Resources::from([(provider.into(), provider.into())]);
    for group in [
        ".licenses",
        ".mcp-win",
        ".speech-libs-win",
        ".speech-win",
        ".vision-win",
    ] {
        for (source, dest) in config(group)["bundle"]["resources"].as_object().unwrap() {
            let source = source.strip_prefix("../").unwrap();
            let dest = dest.as_str().unwrap();
            assert!(resource_path(dest) && resource_path(source));
            assert!(expected.insert(dest.into(), source.into()).is_none());
        }
    }
    assert_eq!(expected.len(), 9);
    expected
}

#[test]
fn package_allowlist_matches_the_shipping_resource_maps() {
    let script = text(PACKAGER, 1024 * 1024).replace("\r\n", "\n");
    let body = script.split_once("$Resources = [ordered]@{\n").unwrap().1;
    let mut actual = Resources::new();
    for line in body.split_once("\n}").unwrap().0.lines() {
        let pair = line
            .strip_prefix("    '")
            .unwrap()
            .strip_suffix('\'')
            .unwrap();
        let (dest, source) = pair.split_once("' = '").unwrap();
        assert!(actual.insert(dest.into(), source.into()).is_none());
    }
    assert_eq!(actual, resources());
    let lower = script.to_ascii_lowercase();
    for forbidden in ["remove-item", "invoke-expression", "::delete("] {
        assert!(!lower.contains(forbidden));
    }
    for word in lower.split(|ch: char| !ch.is_ascii_alphanumeric() && ch != '_') {
        assert!(!matches!(word, "npm" | "python" | "nsis"));
    }
}

#[test]
fn native_entry_points_stop_before_the_standard_build() {
    for (path, build) in [
        ("scripts/build-windows-app.ps1", "build-windows-native-runtime.ps1"),
        ("scripts/build-exe.ps1", "build-windows-native-installer.ps1"),
    ] {
        let script = text(path, 1024 * 1024);
        let entry = script.split_once("# Standard build.").unwrap().0;
        ordered(
            entry,
            &[
                "if ($PSCmdlet.ParameterSetName -eq 'Native')",
                "windows-native-entry.ps1",
                "Get-VayunNativeStageArgs",
                build,
                "return",
                "}",
            ],
        );
        assert!(!entry.contains("Start-Process"));
    }
    // The installer that people get is a native build too, and says so.
    ordered(
        &text("scripts/build-windows-app.ps1", 1024 * 1024),
        &[
            "# Standard build.",
            "Move-VayunRetiredResources $Root",
            "--features native-runtime @CargoOptions",
            "'native-runtime' -cnotin $Artifact.features",
            "Assert-VayunNativeImage",
            "Assert-VayunExecutable $Desktop",
        ],
    );
    ordered(
        &text("scripts/build-exe.ps1", 1024 * 1024),
        &[
            "# Standard build.",
            "provision-windows-native-deps.ps1",
            "Write-VayunNativeNotices",
            "build-windows-mcp.ps1",
            "build-windows-app.ps1\" -Package",
            "tauri.js bundle --bundles nsis",
            "Assert-VayunStandardManifest",
            "Assert-VayunNativeImage",
        ],
    );
    let refresh = text("scripts/windows-native-inputs.ps1", 1024 * 1024);
    ordered(
        &refresh,
        &[
            "node $Checker --noEmit",
            "node $Bundler build",
            "build-windows-mcp.ps1\" -Stage -Isolated",
            "cargo build --offline --locked --release --jobs 1",
        ],
    );
}

#[test]
fn native_build_restores_the_release_and_publishes_both_receipts() {
    let script = text(PACKAGER, 1024 * 1024);
    for marker in [
        "'native-runtime,tauri/custom-protocol'",
        "cargo build --offline --locked --release --jobs 1",
        "--bin vayun",
        "'native-runtime' -cnotin $Artifact.features",
        "'native-drive' -cnotin $Artifact.features",
        "$Artifact.executable -ne $Desktop",
        "$Saved['vayun.exe'] -eq $Digest",
        "ReparsePoint",
        "$Item.LinkType",
        "$Notices = Join-Path $Work 'THIRD_PARTY_LICENSES.txt'",
        "$NoticeReceipt = Join-Path $Work 'native-notices.sha256'",
        "$Receipt = Join-Path $Work 'native.sha256'",
        "windows-native-notices.ps1",
    ] {
        assert!(script.contains(marker), "missing safeguard {marker}");
    }
    ordered(
        &script,
        &[
            "function New-VayunDesktop",
            "[IO.File]::Copy($Live, $Backup)",
            "Invoke-VayunNativeCargo",
            "} finally {",
            "[IO.File]::Replace($Backup, $Live",
            "Compare-Object $BridgeBefore @(Get-VayunBridgeSnapshot)",
            "if ($Key -ceq 'THIRD_PARTY_LICENSES.txt')",
            "$Sources[$Key] = $Notices",
            "continue",
            "if ($AuditOnly)",
            "Assert-VayunPlainPath $NoticeReceipt",
            "Get-VayunDigest $Notices",
            "[IO.File]::ReadAllText($NoticeReceipt)",
            "Write-VayunNativeNotices -Root $Root -OutFile $Notices -RuntimeAssets $Hashes",
            "$Hashes['THIRD_PARTY_LICENSES.txt'] = Get-VayunDigest $Notices",
            "Assert-VayunInventory $Stage",
            "[IO.File]::WriteAllText($NoticeReceipt, $Hashes['THIRD_PARTY_LICENSES.txt']",
            "[IO.File]::WriteAllText($Receipt, $Hashes['vayun.exe']",
            "[IO.Directory]::Move($Stage, $Output)",
        ],
    );
    let notices = text("scripts/windows-native-notices.ps1", 1024 * 1024);
    ordered(
        &notices,
        &[
            "metadata --format-version 1 --locked --offline",
            "--features native-runtime,tauri/custom-protocol,mcp-launcher",
            "function Write-VayunNativeNotices",
            "Get-VayunRustNoticePackages",
            "Get-VayunNodeNoticePackages",
            "Get-VayunNativeLibraryNotices $Root $RuntimeAssets $Crates $Adapted",
            "New-VayunNativeNoticeText $Root $Crates $Npm $Adapted $LibraryText",
            "[IO.FileMode]::CreateNew",
        ],
    );
}

fn receipt(relative: &str) -> String {
    let raw = text(relative, 66);
    let hex = raw.trim_end_matches(['\r', '\n']);
    assert!(hex.len() == 64 && hex.bytes().all(|b| b.is_ascii_hexdigit()));
    hex.to_ascii_lowercase()
}

fn verify_notices(notices: &str) {
    assert_eq!(
        notices.lines().next(),
        Some("Third-party software in Vayun")
    );
    for title in [
        "Rust crates linked into the app (",
        "npm packages bundled into the app's interface (",
        "Code adapted into Vayun's own files (",
    ] {
        assert!(notices.lines().any(|line| {
            line.strip_prefix(title)
                .and_then(|s| s.strip_suffix(')'))
                .and_then(|s| s.parse::<usize>().ok())
                .is_some_and(|count| count > 0)
        }));
    }
    for required in [
        "vayun-realtime 0.1.0 (Apache-2.0)",
        "Additional native Windows components",
        "sherpa-onnx-core 2.0.4 (Apache-2.0)",
        "ONNX Runtime 1.28.2 (MIT)",
        "ThirdPartyNotices.txt:",
        "THIRD PARTY SOFTWARE NOTICES AND INFORMATION",
    ] {
        assert!(
            notices.lines().any(|line| line == required),
            "missing {required}"
        );
    }
    assert!(!notices.contains("Python packages in the agent runtime ("));
    assert!(!notices.contains("bridge/runtime/Lib/site-packages/"));
}

#[test]
fn pinned_notice_texts_match_the_reviewed_versions() {
    for (file, expected) in [
        (
            "onnxruntime-1.28.2-LICENSE.txt",
            "e9861036987ef519430f50a43532184b9fa0889cb6b3a0102acf7651181e8575",
        ),
        (
            "onnxruntime-1.28.2-ThirdPartyNotices.txt",
            "c4fcfa1b48ff5d5b8b269a7d016e491c029d737f362e4d402947cf2514008e5d",
        ),
    ] {
        let source = text(
            &format!("scripts/windows-native-licenses/{file}"),
            1024 * 1024,
        );
        let normalized = source.replace("\r\n", "\n");
        assert_eq!(
            format!("{:x}", Sha256::digest(normalized.trim().as_bytes())),
            expected
        );
    }
}

fn inventory(folder: &str, files: impl Iterator<Item = String>) {
    // Only enter expected directories. Check exact case even on Windows.
    let mut children = BTreeMap::<String, BTreeSet<String>>::new();
    for file in files {
        let mut parent = folder.to_owned();
        for part in file.split('/') {
            children
                .entry(parent.clone())
                .or_default()
                .insert(part.into());
            parent.push('/');
            parent.push_str(part);
        }
    }
    for (dir, mut names) in children {
        for entry in fs::read_dir(checked(&dir, true)).unwrap() {
            let name = entry.unwrap().file_name().into_string().unwrap();
            assert!(names.remove(&name), "unexpected package entry");
        }
        assert!(names.is_empty(), "incomplete native package");
    }
}

fn audit(name: &str) {
    let folder = format!("build/{name}");
    let work = format!("{folder}-work");
    let mut map = resources();
    assert!(map
        .insert("vayun.exe".into(), format!("{work}/native.sha256"))
        .is_none());
    inventory(&folder, map.keys().cloned());
    for (dest, source) in map {
        let expected = match dest.as_str() {
            "vayun.exe" => receipt(&source),
            NOTICES => {
                let notices = text(&format!("{work}/{NOTICES}"), MAX_FILE);
                verify_notices(&notices);
                let hash = receipt(&format!("{work}/native-notices.sha256"));
                assert_eq!(format!("{:x}", Sha256::digest(notices.as_bytes())), hash);
                hash
            }
            "bridge/windows-speech/lib/onnxruntime.dll" => {
                "7f66f939a881baf4f46a2216496798edf4a1429878b646d12674aa62f27d8a25".into()
            }
            "bridge/windows-speech/lib/sherpa-onnx-c-api.dll" => {
                "ed3560d8abd22766f97c873c00e51701fa92be2a2b9a20646e21a8cde681fb6a".into()
            }
            _ => digest(&source),
        };
        assert_eq!(
            digest(&format!("{folder}/{dest}")),
            expected,
            "changed {dest}"
        );
        if dest.ends_with(".exe") || dest.ends_with(".dll") {
            let mut bytes = Vec::new();
            open(&format!("{folder}/{dest}"), MAX_FILE)
                .read_to_end(&mut bytes)
                .unwrap();
            assert!(native_image(&bytes), "not a native x64 image: {dest}");
        }
    }
}

fn candidate(name: &str) -> bool {
    name == "native-runtime"
        || name
            .strip_prefix("native-runtime-")
            .is_some_and(|id| (1..=6).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_digit()))
}

#[test]
fn candidate_paths_are_bounded() {
    for bad in [
        "../a",
        "/root",
        "x//y",
        r"C:\file",
        "x/./y",
        "script.py",
        "X.ZIP",
        "runtime/x",
        "bridge/windows-driver/backend.json",
        "x/computer-use-driver.exe",
        "x/Interop.NativeUIA.dll",
        "x/vayun-screen-stream.exe",
        "x/App.cs",
        "vayun.exe.config",
    ] {
        assert!(!resource_path(bad), "{bad}");
    }
    assert!(candidate("native-runtime") && candidate("native-runtime-012345"));
    for bad in [
        "native-runtime-",
        "native-runtime-1234567",
        "native-runtime-1/..",
        "native-runtime-๒",
    ] {
        assert!(!candidate(bad));
    }
}

#[test]
fn only_native_x64_images_pass() {
    let mut image = vec![0; 640];
    for (at, part) in [
        (0, &b"MZ"[..]),
        (60, &[128]),
        (128, b"PE"),
        (132, &[0x64, 0x86]),
        (152, &[0x0b, 2]),
        (260, &[16]),
    ] {
        image[at..at + part.len()].copy_from_slice(part);
    }
    assert!(native_image(&image));
    // CLR directory address, CLR directory size, x86, PE32, no signature.
    for (at, value) in [(376, 8), (380, 72), (132, 0x4c), (153, 1), (129, 0), (0, 0)] {
        let mut bad = image.clone();
        bad[at] = value;
        assert!(!native_image(&bad), "byte {at}");
    }
    image[376] = 8;
    image[260] = 14; // too few directories to have a CLR entry
    assert!(native_image(&image));
    assert!(!native_image(&image[..300]));
}

#[test]
#[ignore = "Set VAYUN_TEST_NATIVE_RUNTIME to the audited package folder name and run with --include-ignored"]
fn check_finished_package() {
    let name =
        std::env::var_os("VAYUN_TEST_NATIVE_RUNTIME").expect("select a staged native runtime");
    let name = name.to_str().expect("invalid native runtime name");
    assert!(
        candidate(name),
        "expected native-runtime or native-runtime-N"
    );
    audit(name);
}
