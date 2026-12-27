//! The shipped Windows x64 interpreter omits the optional GUI-Actor
//! backend. Settings can answer that one question from the package layout.
//! The regular doctor still imports the runtime. Its optional native file
//! check reuses these paths and makes no claims about runtime imports.
use super::LocalModel;
use std::ffi::OsString;
use std::fs;
use std::io::Read;
use std::path::Path;

// Markers from runtime_probe.py and computer_use.paths. A damaged or nonstandard
// bundle should get the bridge's own explanation, never a guessed answer.
pub(super) const FILES: &[&str] = &[
    "openskydive_bridge/runtime_probe.py",
    "openskydive_bridge/local_status.py",
    "openskydive_bridge/locate_model.py",
    "runtime/python.exe",
    "runtime/python312.dll",
    "runtime/Lib/site.py",
];
pub(super) const PACKAGES: &[&str] = &[
    "numpy/__init__.py",
    "PIL/__init__.py",
    "computer_use/paths.py",
    "computer_use_agent/__init__.py",
    "computer_use_mcp/__init__.py",
    "computer_use_native_tools/native.py",
    "openjiuwen/core/common/logging/log_config.py",
    "openjiuwen/harness/__init__.py",
    "anthropic/__init__.py",
    "httpcore/__init__.py",
    "trafilatura/__init__.py",
];
pub(super) const DRIVER: &[&str] = &[
    "computer-use-driver.exe",
    "computer-use-capture.exe",
    "computer-use-child-session.exe",
    "Interop.NativeUIA.dll",
];
const DEFAULT_REASON: &str = "no local model backend: MLX needs Apple silicon, not win32/AMD64; \
    PyTorch is not installed (torch, torchvision, transformers, safetensors missing)";

const MLX_REASON: &str = "no local model backend: MLX needs Apple silicon, not win32/AMD64";
const TORCH_REASON: &str =
    "no local model backend: PyTorch is not installed (torch, torchvision, transformers, safetensors missing)";
const CLASSIC_REASON: &str =
    "the classic agent is chosen (VAYUN_AGENT=classic); only the default agent, jiuwen, uses the local model";

// The only .pth file in the packaged runtime. Never evaluate it. A new
// import root, including a local-model add-on, needs real Python discovery.
fn stock_paths(site: &Path) -> Option<()> {
    let mut text = String::new();
    fs::File::open(site.join("pywin32.pth"))
        .ok()?
        .take(4097)
        .read_to_string(&mut text)
        .ok()?;
    let paths = text
        .lines()
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.starts_with('#'));
    (text.len() <= 4096 && paths.eq(["win32", r"win32\lib", "pythonwin", "import pywin32_bootstrap"])).then_some(())
}

fn stock(dir: &Path) -> Option<()> {
    let runtime = dir.join("runtime");
    let lib = runtime.join("Lib");
    let site = lib.join("site-packages");
    if !dir.is_absolute()
        || dir.join(".venv").try_exists().ok()?
        || FILES.iter().any(|p| !dir.join(p).is_file())
        || PACKAGES.iter().any(|p| !site.join(p).is_file())
    {
        return None;
    }
    super::native::driver(dir, super::native::DriverCheck::Manifest)?;
    stock_paths(&site)?;
    // Match Python's -B -s -E -m launch. Look only at the import roots,
    // including extension modules and namespace packages. Never walk weights.
    let roots = [
        dir.to_owned(),
        runtime.join("DLLs"),
        runtime,
        lib,
        site.clone(),
        site.join("win32"),
        site.join("win32/lib"),
        site.join("pythonwin"),
    ];
    for root in roots {
        if root == site.join("pythonwin") && !root.try_exists().ok()? {
            continue;
        }
        for entry in fs::read_dir(&root).ok()? {
            let name = entry.ok()?.file_name().to_str()?.to_ascii_lowercase();
            let stem = name.split('.').next()?;
            if matches!(
                stem,
                "torch" | "torchvision" | "transformers" | "safetensors" | "sitecustomize" | "usercustomize"
            ) || (name.ends_with(".pth") && !(root == site && name == "pywin32.pth"))
                || name.ends_with("._pth")
                || matches!(name.as_str(), "pyvenv.cfg" | "python312.zip")
            {
                return None;
            }
        }
    }
    Some(())
}

pub(super) fn inspect(dir: &Path, var: impl Fn(&str) -> Option<OsString>) -> Option<LocalModel> {
    let option = |key| Some(var(key).unwrap_or_default().to_str()?.trim().to_ascii_lowercase());
    let agent = match option("VAYUN_AGENT")?.as_str() {
        "" | "default" | "jiuwen" => true,
        "classic" => false,
        _ => return None,
    };
    if !matches!(option("PROCESSOR_ARCHITEW6432")?.as_str(), "" | "amd64")
        || !matches!(option("PROCESSOR_ARCHITECTURE")?.as_str(), "" | "amd64")
    {
        return None;
    }
    // locate_model.choose checks the off switch before backend selection.
    // An absent or empty backend means auto. Whitespace alone is invalid.
    let reason = if matches!(option("VAYUN_LOCATE")?.as_str(), "off" | "0" | "false" | "no") {
        "turned off with VAYUN_LOCATE"
    } else {
        let choice = var("VAYUN_LOCATE_BACKEND").unwrap_or_default();
        match choice.to_str()?.trim().to_ascii_lowercase().as_str() {
            "" if choice.is_empty() => DEFAULT_REASON,
            "auto" => DEFAULT_REASON,
            "mlx" => MLX_REASON,
            "torch" => TORCH_REASON,
            // Python reports an invalid selection as Unavailable. Classic
            // takes precedence over that reason, so its value is never shown.
            _ if !agent => CLASSIC_REASON,
            _ => return None,
        }
    };
    // local_status.status prefers the inactive-agent reason. Only answer
    // after confirming that the stock package still lacks these backends.
    stock(dir)?;
    let reason = if agent { reason } else { CLASSIC_REASON };
    Some(LocalModel {
        agent,
        locate: false,
        watch_and_click: false,
        reason: Some(reason.to_owned()),
        stream: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> tempfile::TempDir {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path();
        let site = dir.join("runtime/Lib/site-packages");
        super::super::native::put_driver(dir);
        for (base, names) in [(dir, FILES), (site.as_path(), PACKAGES)] {
            for name in names {
                let file = base.join(name);
                fs::create_dir_all(file.parent().unwrap()).unwrap();
                fs::write(file, []).unwrap();
            }
        }
        fs::create_dir_all(dir.join("runtime/DLLs")).unwrap();
        fs::create_dir_all(site.join("win32/lib")).unwrap();
        fs::write(
            site.join("pywin32.pth"),
            "# paths\r\nwin32\r\nwin32\\lib\r\npythonwin\r\nimport pywin32_bootstrap\r\n",
        )
        .unwrap();
        root
    }

    #[test]
    fn packaged_status_reports_only_known_off_states() {
        let root = fixture();
        let status = inspect(root.path(), |_| None).unwrap();
        assert!(status.agent && !status.locate && !status.watch_and_click && status.stream.is_none());
        assert_eq!(status.reason.as_deref(), Some(DEFAULT_REASON));
        for flag in [" OFF ", "0", "No", "false"] {
            let status = inspect(root.path(), |key| (key == "VAYUN_LOCATE").then(|| flag.into())).unwrap();
            assert_eq!(status.reason.as_deref(), Some("turned off with VAYUN_LOCATE"));
        }
    }

    #[test]
    fn explicit_backend_choices_match_python_when_the_bundle_has_no_optional_backend() {
        let root = fixture();
        for (choice, reason) in [
            ("torch", TORCH_REASON),
            (" TORCH ", TORCH_REASON),
            ("MlX", MLX_REASON),
            ("", DEFAULT_REASON),
            ("auto", DEFAULT_REASON),
        ] {
            let status = inspect(root.path(), |key| match key {
                "VAYUN_LOCATE" => Some("1".into()),
                "VAYUN_LOCATE_BACKEND" => Some(choice.into()),
                _ => None,
            })
            .unwrap();
            assert!(status.agent && !status.locate && !status.watch_and_click && status.stream.is_none());
            assert_eq!(status.reason.as_deref(), Some(reason));
        }
    }

    #[test]
    fn disabled_model_and_classic_agent_keep_their_precedence() {
        let root = fixture();
        for (choice, active, reason) in [
            ("jiuwen", true, "turned off with VAYUN_LOCATE"),
            ("classic", false, CLASSIC_REASON),
            (" Classic ", false, CLASSIC_REASON),
        ] {
            let status = inspect(root.path(), |key| match key {
                "VAYUN_AGENT" => Some(choice.into()),
                "VAYUN_LOCATE" => Some("OFF".into()),
                "VAYUN_LOCATE_BACKEND" => Some("torch".into()),
                _ => None,
            })
            .unwrap();
            assert_eq!(status.agent, active);
            assert!(!status.locate && !status.watch_and_click && status.stream.is_none());
            assert_eq!(status.reason.as_deref(), Some(reason));
        }
        let classic = inspect(root.path(), |key| (key == "VAYUN_AGENT").then(|| "classic".into())).unwrap();
        assert!(!classic.agent);
        assert_eq!(classic.reason.as_deref(), Some(CLASSIC_REASON));
    }

    #[test]
    fn unknown_selection_and_other_architectures_require_the_full_probe() {
        let root = fixture();
        for (name, value) in [
            ("VAYUN_AGENT", "typo"),
            ("VAYUN_LOCATE_BACKEND", "typo"),
            ("VAYUN_LOCATE_BACKEND", " "),
            ("PROCESSOR_ARCHITEW6432", "ARM64"),
        ] {
            assert!(inspect(root.path(), |key| (key == name).then(|| value.into())).is_none());
        }
    }

    #[test]
    fn classic_takes_precedence_over_an_unavailable_backend_without_echoing_its_value() {
        let root = fixture();
        // Python's choose() returns Unavailable for invalid choices. In that
        // branch local_status.status() reports not_used before found.reason.
        for backend in [" ", "unknown", "invalid\nselection"] {
            let result = inspect(root.path(), |key| match key {
                "VAYUN_AGENT" => Some(" Classic ".into()),
                "VAYUN_LOCATE_BACKEND" => Some(backend.into()),
                _ => None,
            })
            .unwrap();
            assert!(!result.agent && !result.locate && !result.watch_and_click && result.stream.is_none());
            assert_eq!(result.reason.as_deref(), Some(CLASSIC_REASON));
        }
    }

    #[test]
    fn classic_with_an_unknown_backend_still_requires_an_unmodified_package() {
        let root = fixture();
        let check = |arch: &str| {
            inspect(root.path(), |key| match key {
                "PROCESSOR_ARCHITECTURE" => Some(arch.into()),
                "VAYUN_AGENT" => Some("classic".into()),
                "VAYUN_LOCATE_BACKEND" => Some("unknown".into()),
                _ => None,
            })
        };
        assert!(check("ARM64").is_none());
        for relative in [".venv", "runtime/Lib/site-packages/extra.pth", "runtime/Lib/torch.py"] {
            let path = root.path().join(relative);
            fs::write(&path, []).unwrap();
            assert!(check("AMD64").is_none());
            fs::remove_file(path).unwrap();
        }
        fs::remove_file(root.path().join("openskydive_bridge/local_status.py")).unwrap();
        assert!(check("AMD64").is_none());
    }

    #[test]
    fn a_damaged_runtime_or_an_optional_backend_requires_the_full_probe() {
        let root = fixture();
        let dir = root.path();
        let site = dir.join("runtime/Lib/site-packages");
        for path in [
            dir.join(".venv"),
            dir.join("torch"),
            dir.join("runtime/python312._pth"),
            dir.join("runtime/Lib/sitecustomize.py"),
            site.join("transformers"),
            site.join("torchvision.cp312-win_amd64.pyd"),
            site.join("safetensors.py"),
            site.join("addon.pth"),
            dir.join("windows-driver/backend-status.json"),
        ] {
            fs::write(&path, []).unwrap();
            assert!(inspect(dir, |_| None).is_none());
            fs::remove_file(path).unwrap();
        }
        fs::remove_file(site.join("numpy/__init__.py")).unwrap();
        assert!(inspect(dir, |_| None).is_none());
    }

    #[test]
    fn settings_needs_one_matching_driver_manifest_at_the_dedicated_location() {
        let tmp = fixture();
        let dir = tmp.path();
        let old = dir.join("runtime/Lib/site-packages/computer_use/_resources");
        let current = dir.join("windows-driver");
        fs::rename(&current, &old).unwrap();
        assert!(inspect(dir, |_| None).is_none());
        super::super::native::put_driver(dir);
        assert!(inspect(dir, |_| None).is_none());
        fs::rename(&old, dir.join("removed")).unwrap();
        fs::create_dir_all(old.join("os_adapter/windows/.build")).unwrap();
        assert!(inspect(dir, |_| None).is_some());
        let manifest = current.join("manifest.json");
        let mut data: serde_json::Value = serde_json::from_slice(&fs::read(&manifest).unwrap()).unwrap();
        data["os_adapter/windows/.build/computer-use-driver.exe"] = "0".repeat(64).into();
        fs::write(&manifest, data.to_string()).unwrap();
        assert!(inspect(dir, |_| None).is_none());
    }

    #[test]
    fn changes_to_the_known_search_paths_require_the_full_probe() {
        let root = fixture();
        let pth = root.path().join("runtime/Lib/site-packages/pywin32.pth");
        fs::write(pth, "win32\nwin32\\lib\npythonwin\nimport pywin32_bootstrap\nextra\n").unwrap();
        assert!(inspect(root.path(), |_| None).is_none());
    }
}
