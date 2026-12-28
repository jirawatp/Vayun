//! Windows readiness check for the user-provided GUI-Actor snapshot.
//! No enumeration, downloads, Python cache records, staging or inference.
//! A passing check describes only the handles opened here. A future model
//! loader must verify and consume its own pinned handles before use.

use ring::digest::{Context, SHA256};
use std::ffi::OsString;
use std::fs::{File, OpenOptions};
use std::io::{self, Read, Seek};
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Component, Path, PathBuf, Prefix};
use windows_sys::Win32::Storage::FileSystem::{
    GetDriveTypeW, FILE_ATTRIBUTE_DEVICE, FILE_ATTRIBUTE_OFFLINE, FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS,
    FILE_ATTRIBUTE_RECALL_ON_OPEN, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_NO_RECALL,
    FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE,
};

pub(crate) const REVISION: &str = "8f87b366d004425a9823502553e2097c71116ece";
const SNAPSHOTS: &str = "models--microsoft--GUI-Actor-2B-Qwen2-VL/snapshots";
const BUFFER: usize = 256 * 1024;

// Exact file sizes and SHA-256 from bridge/openskydive_bridge/locate_weights.py.
// Validate the small files before reading any checkpoint bytes.
type Pin = (&'static str, u64, &'static str);
#[rustfmt::skip]
const MANIFEST: &[Pin] = &[
    ("config.json", 1460, "9257be0c7c2905e7c073f1e488815f4d707535db8ab3c5f5b38c6e790a0b2da4"),
    ("generation_config.json", 249, "e7da972e1e717370381c36eecc02319affb659798b25c6b9fef74d7f8938d4cd"),
    ("preprocessor_config.json", 498, "513a895f4d02f1d630218a522187abf10b3a336dae4e4b3ebe51a091744bb10e"),
    ("chat_template.json", 1049, "94174d7176c52a7192f96fc34eb2cf23c7c2059d63cdbfadca1586ba89731fb7"),
    ("tokenizer.json", 11421331, "9ca6580f6054f3fd7a7bd12c9a6319757c8e6f1106844b6fc595aebca7e9c9dd"),
    ("tokenizer_config.json", 5074, "ac7851bf5d6a7cdf324a9bd5e96eae93e4ccf9838eb9589e769450fabc1bbfb5"),
    ("vocab.json", 2776833, "ca10d7e9fb3ed18575dd1e277a2579c16d108e32f27439684afa0e10b1440910"),
    ("merges.txt", 1671853, "8831e4f1a044471340f7c0a83d7bd71306a5b867e95fd870f74d0c5308a904d5"),
    ("added_tokens.json", 537, "485982fbca98dd8bf990425c870c97159ff27f5aa5394ea7c75e25d461c7842d"),
    ("special_tokens_map.json", 965, "7c677c00f2792dc30d2a0dc450f936cf226c30d3b86d309d9293e9e391f3c850"),
    ("model.safetensors", 4_454_990_312, "63c798ba4fe73c9a92c4d15fa58ca9739774d83bfcd7911d5d2c58310fbd9146"),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Failure {
    Missing,
    UnsafePath,
    Mismatch,
    Unreadable,
}

impl From<io::Error> for Failure {
    fn from(error: io::Error) -> Self {
        match error.kind() {
            io::ErrorKind::NotFound => Self::Missing,
            io::ErrorKind::InvalidInput | io::ErrorKind::NotADirectory => Self::UnsafePath,
            _ => Self::Unreadable,
        }
    }
}

fn folder(var: impl Fn(&str) -> Option<OsString>) -> Result<PathBuf, Failure> {
    let value = |key| var(key).filter(|s| !s.is_empty()).map(PathBuf::from);
    let home = || {
        value("USERPROFILE")
            .or_else(|| {
                let mut root = value("HOMEDRIVE")?.into_os_string();
                root.push(value("HOMEPATH")?);
                Some(root.into())
            })
            .ok_or(Failure::Missing)
    };
    let expand = |path: PathBuf| match path.strip_prefix("~") {
        Ok(rest) if rest.components().all(|part| matches!(part, Component::Normal(_))) => Ok(home()?.join(rest)),
        Ok(_) => Err(Failure::UnsafePath),
        Err(_) => Ok(path),
    };
    if let Some(path) = value("VAYUN_LOCATE_WEIGHTS") {
        return expand(path);
    }
    let hub = if let Some(path) = value("HF_HUB_CACHE") {
        expand(path)?
    } else if let Some(path) = value("HF_HOME") {
        expand(path)?.join("hub")
    } else {
        home()?.join(".cache/huggingface/hub")
    };
    Ok(hub.join(SNAPSHOTS).join(REVISION))
}

fn safe_name(name: &str) -> bool {
    if name.is_empty()
        || name.ends_with([' ', '.'])
        || name.contains([':', '/', '\\', '*', '?', '<', '>', '"', '|'])
        || name.chars().any(char::is_control)
    {
        return false;
    }
    // Win32 recognizes device aliases even with an extension or padding.
    let stem = name
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end()
        .to_ascii_uppercase();
    !matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$")
        && !stem
            .strip_prefix("COM")
            .or_else(|| stem.strip_prefix("LPT"))
            .is_some_and(|n| {
                matches!(
                    n,
                    "0" | "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
                )
            })
}

fn local_disk(path: &Path) -> Result<u8, Failure> {
    let mut parts = path.components();
    let Some(Component::Prefix(prefix)) = parts.next() else {
        return Err(Failure::UnsafePath);
    };
    let Prefix::Disk(letter) = prefix.kind() else {
        return Err(Failure::UnsafePath);
    };
    if parts.next() != Some(Component::RootDir)
        || !(1..=64).contains(&parts.clone().count())
        || !parts.all(|part| matches!(part, Component::Normal(name) if name.to_str().is_some_and(safe_name)))
    {
        return Err(Failure::UnsafePath);
    }
    Ok(letter)
}

fn local_attributes(attributes: u32) -> bool {
    attributes
        & (FILE_ATTRIBUTE_DEVICE
            | FILE_ATTRIBUTE_REPARSE_POINT
            | FILE_ATTRIBUTE_OFFLINE
            | FILE_ATTRIBUTE_RECALL_ON_OPEN
            | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS)
        == 0
}

fn pin(path: &Path, directory: bool, contents: bool) -> Result<(File, u64), Failure> {
    let mut options = OpenOptions::new();
    if contents {
        options.read(true);
    } else {
        options.access_mode(FILE_READ_ATTRIBUTES);
    }
    let file = options
        .share_mode(if directory {
            FILE_SHARE_READ | FILE_SHARE_WRITE
        } else {
            FILE_SHARE_READ
        })
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_OPEN_NO_RECALL)
        .open(path)?;
    let meta = file.metadata()?;
    let expected = if directory { meta.is_dir() } else { meta.is_file() };
    if !local_attributes(meta.file_attributes()) || !expected {
        return Err(Failure::UnsafePath);
    }
    Ok((file, meta.len()))
}

fn pin_folder(path: &Path) -> Result<Vec<File>, Failure> {
    let letter = local_disk(path)?;
    let root = [u16::from(letter), 58, 92, 0];
    // SAFETY: The drive root is a NUL-terminated UTF-16 string. Reject
    // mapped drives before opening any path components. DRIVE_FIXED = 3.
    if unsafe { GetDriveTypeW(root.as_ptr()) } != 3 {
        return Err(Failure::UnsafePath);
    }
    // Open parents first without following reparses or allowing renames.
    let mut held = Vec::new();
    for part in path
        .ancestors()
        .filter(|p| p.is_absolute())
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
    {
        held.push(pin(part, true, false)?.0);
    }
    Ok(held)
}

#[cfg(test)]
fn verify(file: &mut impl Read, size: u64, expected: &str, buffer: &mut [u8]) -> Result<(), Failure> {
    verify_until(file, size, expected, buffer, &|| false)
}

fn verify_until(
    file: &mut impl Read,
    size: u64,
    expected: &str,
    buffer: &mut [u8],
    stop: &dyn Fn() -> bool,
) -> Result<(), Failure> {
    use std::fmt::Write;
    let mut hash = Context::new(&SHA256);
    let mut bounded = file.take(size + 1);
    loop {
        if stop() {
            return Err(Failure::Unreadable);
        }
        let n = bounded.read(buffer)?;
        if n == 0 {
            break;
        }
        hash.update(&buffer[..n]);
    }
    let mut actual = String::with_capacity(64);
    for byte in hash.finish().as_ref() {
        write!(actual, "{byte:02x}").expect("writing to a string");
    }
    if bounded.limit() != 1 || actual != expected {
        return Err(Failure::Mismatch);
    }
    Ok(())
}

fn inspect(path: &Path, pins: &[Pin], full: bool) -> Result<(), Failure> {
    open(path, pins, full, &|| false).map(|_| ())
}

fn open(
    path: &Path,
    pins: &[Pin],
    full: bool,
    stop: &dyn Fn() -> bool,
) -> Result<std::collections::BTreeMap<&'static str, File>, Failure> {
    let _parents = pin_folder(path)?;
    let mut files = Vec::with_capacity(pins.len());
    for &(name, size, digest) in pins {
        if !safe_name(name) {
            return Err(Failure::UnsafePath);
        }
        let (file, length) = pin(&path.join(name), false, full)?;
        if length != size {
            return Err(Failure::Mismatch);
        }
        files.push((name, file, size, digest));
    }
    let mut pinned = std::collections::BTreeMap::new();
    if full {
        let mut buffer = vec![0; BUFFER];
        for (name, mut file, size, digest) in files {
            verify_until(&mut file, size, digest, &mut buffer, stop)?;
            file.rewind()?;
            pinned.insert(name, file);
        }
    }
    Ok(pinned)
}

/// Return only verified, write-locked handles. Never reopen by name after hashing.
pub(super) fn model(stop: &dyn Fn() -> bool) -> Option<(Vec<u8>, File)> {
    if stop() {
        return None;
    }
    let path = folder(|key| std::env::var_os(key)).ok()?;
    let mut pinned = open(&path, MANIFEST, true, stop).ok()?;
    let mut tokenizer = Vec::new();
    pinned
        .remove("tokenizer.json")?
        .take(12 * 1024 * 1024)
        .read_to_end(&mut tokenizer)
        .ok()?;
    Some((tokenizer, pinned.remove("model.safetensors")?))
}

/// The normal readiness probe checks metadata only. Full hashing is for
/// an explicit manual check and reads from the same handles it validated.
pub(crate) fn check(full: bool) -> Result<(), Failure> {
    let path = folder(|key| std::env::var_os(key))?;
    inspect(&path, MANIFEST, full)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    const ABC: &str = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
    const TINY: &[Pin] = &[
        ("config.json", 3, ABC),
        (
            "model.safetensors",
            5,
            "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824",
        ),
    ];

    #[test]
    fn paths_follow_the_pinned_cache_precedence_without_probing_alternatives() {
        let choose = |vars: &[(&str, &str)]| {
            folder(|key| {
                vars.iter()
                    .find(|pair| pair.0 == key)
                    .map(|pair| OsString::from(pair.1))
            })
        };
        let config = [
            ("VAYUN_LOCATE_WEIGHTS", r"D:\configured"),
            ("HF_HUB_CACHE", r"E:\supplied-hub"),
            ("HF_HOME", r"E:\supplied-home"),
            ("USERPROFILE", r"C:\Users\local"),
        ];
        let snapshot = |path: &str| Path::new(path).join(SNAPSHOTS).join(REVISION);
        assert_eq!(choose(&config), Ok(PathBuf::from(r"D:\configured")));
        assert_eq!(choose(&config[1..]), Ok(snapshot(r"E:\supplied-hub")));
        assert_eq!(choose(&config[2..]), Ok(snapshot(r"E:\supplied-home\hub")));
        assert_eq!(
            choose(&config[3..]),
            Ok(snapshot(r"C:\Users\local\.cache\huggingface\hub"))
        );
        assert_eq!(choose(&[]), Err(Failure::Missing));
        assert_eq!(
            choose(&[("HF_HUB_CACHE", "~/local"), ("USERPROFILE", r"C:\Users\local")]),
            Ok(snapshot(r"C:\Users\local\local")),
        );
        let invalid = choose(&[("VAYUN_LOCATE_WEIGHTS", "relative"), ("HF_HOME", r"C:\fallback")]).unwrap();
        assert_eq!(local_disk(&invalid), Err(Failure::UnsafePath));
        assert_eq!(MANIFEST.len(), 11);
        assert!(MANIFEST.iter().all(|(name, size, digest)| {
            safe_name(name) && *size > 0 && digest.len() == 64 && digest.bytes().all(|b| b.is_ascii_hexdigit())
        }));
    }

    #[test]
    fn reject_remote_device_and_ambiguous_paths_before_disk_access() {
        for path in [
            r"\\server\share\model",
            r"\\?\C:\model",
            r"\\.\C:\model",
            r"C:relative",
            r"\folder",
            r"C:\",
            r"C:\cache\..\model",
            r"C:\cache:stream",
            r"C:\NUL.txt",
            r"C:\COM1",
            r"C:\lpt².txt",
            r"C:\folder.",
            r"C:\folder ",
            r"C:\cache\*",
            "C:\\foo\0bar",
        ] {
            assert_eq!(local_disk(Path::new(path)), Err(Failure::UnsafePath));
        }
        assert_eq!(local_disk(Path::new(r"C:\โฟลเดอร์\GUI-Actor")), Ok(b'C'));
        for flag in [
            FILE_ATTRIBUTE_REPARSE_POINT,
            FILE_ATTRIBUTE_DEVICE,
            FILE_ATTRIBUTE_OFFLINE,
            FILE_ATTRIBUTE_RECALL_ON_OPEN,
            FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS,
        ] {
            assert!(!local_attributes(flag));
        }
    }

    #[test]
    fn metadata_never_attests_content_and_manual_checks_ignore_external_records() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path();
        fs::write(path.join("config.json"), b"abc").unwrap();
        let model = path.join("model.safetensors");
        assert_eq!(inspect(path, TINY, false), Err(Failure::Missing));
        fs::write(&model, b"short!").unwrap();
        assert_eq!(inspect(path, TINY, false), Err(Failure::Mismatch));
        fs::write(&model, b"hello").unwrap();
        fs::write(path.join("verified.json"), b"invalid external record").unwrap();
        fs::write(path.join("ignored.safetensors"), b"other").unwrap();
        assert_eq!(inspect(path, TINY, false), Ok(()));
        assert_eq!(inspect(path, TINY, true), Ok(()));
        assert!(matches!(open(path, TINY, true, &|| true), Err(Failure::Unreadable)));
        let mut verified = open(path, TINY, true, &|| false).unwrap();
        let mut data = Vec::new();
        verified
            .get_mut("model.safetensors")
            .unwrap()
            .read_to_end(&mut data)
            .unwrap();
        assert_eq!(data, b"hello");
        assert!(fs::write(&model, b"other").is_err());
        drop(verified);
        fs::write(&model, b"wrong").unwrap();
        assert_eq!(inspect(path, TINY, false), Ok(()));
        assert_eq!(inspect(path, TINY, true), Err(Failure::Mismatch));
        fs::remove_file(&model).unwrap();
        fs::create_dir(&model).unwrap();
        assert_eq!(inspect(path, TINY, false), Err(Failure::UnsafePath));
    }

    #[test]
    fn bounded_hash_detects_early_eof_growth_and_same_length_changes() {
        let mut buffer = [0; 2];
        assert_eq!(verify(&mut &b"abc"[..], 3, ABC, &mut buffer), Ok(()));
        for mut bytes in [b"ab".as_slice(), b"abcd", b"abd"] {
            assert_eq!(verify(&mut bytes, 3, ABC, &mut buffer), Err(Failure::Mismatch));
        }
        let mut runaway = b"abcdef".as_slice();
        assert_eq!(verify(&mut runaway, 3, ABC, &mut buffer), Err(Failure::Mismatch));
        assert_eq!(runaway, b"ef");
    }
}
