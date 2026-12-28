//! The name of the program that owns a window, as Windows shows it: the
//! file's description, or its file name. Read on this PC and compared with
//! the names of saved app notes. It is never sent, logged or kept.
use windows_sys::Win32::{
    Foundation::{CloseHandle, HWND},
    Storage::FileSystem::{GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW},
    System::Threading::{OpenProcess, QueryFullProcessImageNameW, PROCESS_QUERY_LIMITED_INFORMATION},
    UI::WindowsAndMessaging::GetWindowThreadProcessId,
};

const MAX_PATH: usize = 4096;
const MAX_VERSION_INFO: u32 = 1024 * 1024;
const MAX_NAME: usize = 256;

pub(super) fn of_window(window: isize) -> Option<String> {
    let mut pid = 0;
    // SAFETY: a stale window only leaves pid at zero, and pid outlives the call.
    unsafe { GetWindowThreadProcessId(window as HWND, &mut pid) };
    of_file(&image(pid)?)
}

fn image(pid: u32) -> Option<String> {
    if pid == 0 {
        return None;
    }
    let mut path = vec![0u16; MAX_PATH];
    let mut length = MAX_PATH as u32;
    // SAFETY: the handle is checked and closed once. The buffer holds `length` units, and Windows writes no more.
    let read = unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if process.is_null() {
            return None;
        }
        let read = QueryFullProcessImageNameW(process, 0, path.as_mut_ptr(), &mut length);
        CloseHandle(process);
        read
    };
    (read != 0).then(|| String::from_utf16(path.get(..length as usize)?).ok())?
}

fn of_file(path: &str) -> Option<String> {
    let stem = std::path::Path::new(path).file_stem()?.to_str()?;
    // One frame process owns the window of every Store app. Its name says nothing about the app.
    if stem.eq_ignore_ascii_case("ApplicationFrameHost") {
        return None;
    }
    // Opening a file on a share could wait for the network. Its name is enough.
    let described = if path.starts_with(r"\\") {
        None
    } else {
        description(path)
    };
    let name = described.as_deref().map(str::trim).filter(|name| usable(name));
    name.or_else(|| usable(stem).then_some(stem)).map(str::to_owned)
}

fn usable(name: &str) -> bool {
    !name.is_empty() && name.len() <= MAX_NAME && !name.chars().any(char::is_control)
}

fn description(path: &str) -> Option<String> {
    let file: Vec<u16> = path.encode_utf16().chain([0]).collect();
    // SAFETY: `file` ends with a zero. The handle argument is unused and may be null.
    let size = unsafe { GetFileVersionInfoSizeW(file.as_ptr(), std::ptr::null_mut()) };
    if size == 0 || size > MAX_VERSION_INFO {
        return None;
    }
    // Whole words keep the 16-bit values below aligned.
    let mut block = vec![0u32; (size as usize).div_ceil(4)];
    // SAFETY: the block holds at least `size` bytes.
    if unsafe { GetFileVersionInfoW(file.as_ptr(), 0, size, block.as_mut_ptr().cast()) } == 0 {
        return None;
    }
    let translation = value(&block, r"\VarFileInfo\Translation", 1)?;
    let [language, page, ..] = translation.as_slice() else {
        return None;
    };
    let text = value(
        &block,
        &format!(r"\StringFileInfo\{language:04x}{page:04x}\FileDescription"),
        2,
    )?;
    let end = text.iter().position(|unit| *unit == 0).unwrap_or(text.len());
    String::from_utf16(&text[..end]).ok()
}

/// A copy of one value. Windows counts a text in 16-bit units (`unit` 2) and other values in bytes (`unit` 1).
fn value(block: &[u32], name: &str, unit: usize) -> Option<Vec<u16>> {
    let query: Vec<u16> = name.encode_utf16().chain([0]).collect();
    let mut start = std::ptr::null_mut();
    let mut length = 0u32;
    // SAFETY: the query ends with a zero, and both results outlive the call.
    if unsafe { VerQueryValueW(block.as_ptr().cast(), query.as_ptr(), &mut start, &mut length) } == 0 {
        return None;
    }
    let whole = block.as_ptr().cast::<u8>() as usize;
    let offset = (start as usize).checked_sub(whole)?;
    let bytes = (length as usize).checked_mul(unit)?;
    // A damaged file cannot make this read past the block that was copied.
    if offset % 2 != 0 || offset.checked_add(bytes)? > block.len() * 4 {
        return None;
    }
    // SAFETY: the range lies inside `block`, is aligned for u16, and is copied before the borrow ends.
    Some(unsafe { std::slice::from_raw_parts(start.cast::<u16>(), bytes / 2) }.to_vec())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_program_is_named_by_its_description_or_its_file() {
        // tauri-build gives every binary of this crate the product's description.
        let own = image(std::process::id()).unwrap();
        assert_eq!(of_file(&own).as_deref(), Some("Vayun"));
        assert_eq!(of_file(r"C:\absent\Sample App.exe").as_deref(), Some("Sample App"));
        assert_eq!(of_file(r"\\absent\share\Sample.exe").as_deref(), Some("Sample"));
        assert_eq!(of_file(r"C:\Windows\System32\ApplicationFrameHost.exe"), None);
        assert_eq!(of_file(""), None);
        assert_eq!(image(0), None);
        assert_eq!(of_window(0), None);
    }

    #[test]
    fn a_name_that_cannot_be_an_app_note_is_no_name() {
        for name in ["", "line\nbreak", &"x".repeat(MAX_NAME + 1)] {
            assert!(!usable(name));
        }
        assert!(usable("สมุดบันทึก"));
    }
}
