//! Unpack only regular model files at the release archive root into a new
//! staging directory. No tar metadata, links, devices or nested paths are applied.
use super::{cache, ASR, DISK, MISMATCH};
use bzip2::read::BzDecoder;
use std::{
    fs,
    io::{self, Read},
    path::Path,
};

const UNPACK_LIMIT: u64 = 512 * 1024 * 1024;
const ENTRY_LIMIT: usize = 4096;

fn safe_component(name: &str) -> bool {
    let stem = name
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end()
        .to_ascii_uppercase();
    !name.is_empty()
        && !name.ends_with(['.', ' '])
        && !name.chars().any(|c| c.is_control() || r#"\:*?"<>|"#.contains(c))
        && !matches!(stem.as_str(), "CON" | "NUL" | "PRN" | "AUX" | "CONIN$" | "CONOUT$")
        && !["COM", "LPT"].iter().any(|prefix| {
            stem.strip_prefix(*prefix).is_some_and(|tail| {
                matches!(
                    tail,
                    "0" | "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
                )
            })
        })
}

fn root_file(name: &str, dir: bool) -> Result<Option<&str>, String> {
    let path = name.strip_prefix("./").unwrap_or(name);
    let path = if dir {
        path.strip_suffix('/').unwrap_or(path)
    } else {
        path
    };
    let mut parts = path.split('/');
    if parts.next() != Some(ASR) || !parts.clone().all(safe_component) {
        return Err(MISMATCH.into());
    }
    if dir {
        return Ok(None);
    }
    let file = parts.next().ok_or(MISMATCH)?;
    Ok(parts.next().is_none().then_some(file))
}

pub(super) fn unpack(file: fs::File, work: &Path) -> Result<(), String> {
    let root = work.join(ASR);
    fs::create_dir(&root).map_err(|_| DISK)?;
    let _pinned = cache::pin_dir(&root)?;
    let mut tar = tar::Archive::new(BzDecoder::new(file).take(UNPACK_LIMIT + 1));
    let mut total = 0;
    let mut required = [false; 4];
    for (index, item) in tar.entries().map_err(|_| MISMATCH)?.enumerate() {
        let mut item = item.map_err(|_| MISMATCH)?;
        let kind = item.header().entry_type();
        if index >= ENTRY_LIMIT || !(kind.is_dir() || kind.is_file()) || item.link_name_bytes().is_some() {
            return Err(MISMATCH.into());
        }
        let size = item.size();
        if size > UNPACK_LIMIT - total {
            return Err(MISMATCH.into());
        }
        total += size;
        let bytes = item.path_bytes();
        let name = std::str::from_utf8(&bytes).map_err(|_| MISMATCH)?;
        let Some(file) = root_file(name, kind.is_dir())? else {
            continue;
        };
        let mut out = cache::new_file(&root.join(file))?;
        if size > 0 {
            required[0] |= file == "tokens.txt";
            for (i, stem) in ["encoder", "decoder", "joiner"].iter().enumerate() {
                required[i + 1] |= file.starts_with(*stem) && file.ends_with(".onnx");
            }
        }
        if io::copy(&mut item, &mut out).map_err(|_| DISK)? != size {
            return Err(MISMATCH.into());
        }
    }
    let mut tail = tar.into_inner();
    io::copy(&mut tail, &mut io::sink()).map_err(|_| MISMATCH)?;
    if tail.limit() == 0 || !required.into_iter().all(|present| present) {
        return Err(MISMATCH.into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_traversal_windows_aliases_or_nested_writes() {
        for file in [
            "../outside",
            "folder/../../outside",
            "/path",
            "C:/path",
            "CON.txt",
            "com1",
            "a:stream",
            r"..\parent",
            "name.",
        ] {
            assert!(root_file(&format!("{ASR}/{file}"), false).is_err());
        }
        assert!(root_file("other-release/tokens.txt", false).is_err());
        assert!(root_file("/absolute/file", false).is_err());
        assert_eq!(root_file(&format!("{ASR}/sub/test.wav"), false).unwrap(), None);
        assert_eq!(
            root_file(&format!("{ASR}/tokens.txt"), false).unwrap(),
            Some("tokens.txt")
        );
    }
}
