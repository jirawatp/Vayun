//! Optional personal artwork. The web view decodes the pixels and keeps the bundled mascot on failure.

use std::fs::File;
use std::io::Read;
use std::path::Path;

use base64::{engine::general_purpose::STANDARD, Engine};

const LIMIT: u64 = 8 * 1024 * 1024;
const PNG_HEADER: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR";
const PNG_END: &[u8] = b"\0\0\0\0IEND\xaeB\x60\x82";

/// Read only a regular file. Avoid following a link even if it replaces the file while opening it.
pub(crate) fn load(path: &Path) -> Option<String> {
    let mut options = File::options();
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
        options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    }
    let file = options.read(true).open(path).ok()?;
    let meta = file.metadata().ok()?;
    if !meta.is_file() || meta.len() > LIMIT {
        return None;
    }
    // Bound the read even if another process grows the file after the size check.
    let mut bytes = Vec::with_capacity(meta.len() as usize);
    file.take(LIMIT + 1).read_to_end(&mut bytes).ok()?;
    if bytes.len() as u64 != meta.len()
        || bytes.len() < 33 + 12 + PNG_END.len() // PNG header, at least one data chunk, end
        || !bytes.starts_with(PNG_HEADER)
        || bytes[16..20] != 1536_u32.to_be_bytes()
        || bytes[20..24] != 2288_u32.to_be_bytes()
        || !bytes.ends_with(PNG_END)
    {
        return None;
    }
    let mut url = String::from("data:image/png;base64,");
    STANDARD.encode_string(bytes, &mut url);
    Some(url)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    // Header checks only. Pixel decoding belongs to the web view.
    fn sheet() -> Vec<u8> {
        let mut bytes = PNG_HEADER.to_vec();
        bytes.extend(1536_u32.to_be_bytes());
        bytes.extend(2288_u32.to_be_bytes());
        bytes.extend(b"\x08\x06\0\0\0\0\0\0\0\0\0\0\0IDAT\0\0\0\0");
        bytes.extend(PNG_END);
        bytes
    }

    #[test]
    fn the_sheet_is_returned_without_changes() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sheet.png");
        let bytes = sheet();
        fs::write(&path, &bytes).unwrap();
        let url = load(&path).unwrap();
        let encoded = url.strip_prefix("data:image/png;base64,").unwrap();
        assert_eq!(STANDARD.decode(encoded).unwrap(), bytes);
    }

    #[test]
    fn missing_large_unreadable_or_wrong_format_uses_the_default() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sheet.png");
        assert!(load(dir.path()).is_none());
        assert!(load(&path).is_none());
        fs::write(&path, PNG_HEADER).unwrap();
        assert!(load(&path).is_none());
        for index in [0, 12, 19, 23, sheet().len() - 1] {
            let mut bytes = sheet();
            bytes[index] ^= 1;
            fs::write(&path, bytes).unwrap();
            assert!(load(&path).is_none());
        }
        let mut bytes = sheet();
        bytes.resize(LIMIT as usize, 0);
        bytes.extend(PNG_END);
        fs::write(&path, bytes).unwrap();
        assert!(load(&path).is_none());
    }

    #[cfg(unix)]
    #[test]
    fn a_link_to_a_sheet_is_ignored() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sheet.png");
        fs::write(&path, sheet()).unwrap();
        let link = dir.path().join("link.png");
        std::os::unix::fs::symlink(path, &link).unwrap();
        assert!(load(&link).is_none());
    }
}
