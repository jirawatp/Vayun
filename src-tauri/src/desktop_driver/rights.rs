//! Windows lets a program send input only to programs with the same or fewer
//! rights. Some calls fail silently otherwise, so this is asked first.
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle, RawHandle};
use windows_sys::Win32::{
    Security::{
        GetSidSubAuthority, GetSidSubAuthorityCount, GetTokenInformation, IsValidSid, TokenIntegrityLevel,
        TOKEN_MANDATORY_LABEL, TOKEN_QUERY,
    },
    System::Threading::{GetCurrentProcess, OpenProcess, OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION},
};

/// The process does not have more rights than ours. `None`: unknown, which
/// has to be treated like "no".
pub(crate) fn permitted(pid: u32) -> Option<bool> {
    if pid == 0 {
        return None;
    }
    // SAFETY: a plain call. The result is owned below unless it is null.
    let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if process.is_null() {
        return None;
    }
    // SAFETY: a new handle that nobody else owns or closes.
    let process = unsafe { OwnedHandle::from_raw_handle(process) };
    // SAFETY: a constant that means this process. It is never closed.
    let own = unsafe { GetCurrentProcess() };
    Some(level(process.as_raw_handle())? <= level(own)?)
}

/// Low, medium, high or system, as Windows numbers them.
fn level(process: RawHandle) -> Option<u32> {
    // The answer is a struct with a pointer into the rest of the same buffer.
    // Words of eight bytes keep both aligned.
    let mut buffer = [0u64; 16];
    let mut length = 0;
    // SAFETY: `process` is open. The token is owned as soon as it exists. The
    // buffer is exclusive and its size is passed on. Windows fills in a valid
    // label whose SID lives in the buffer, and it is checked before reading.
    unsafe {
        let mut token = std::ptr::null_mut();
        if OpenProcessToken(process, TOKEN_QUERY, &mut token) == 0 {
            return None;
        }
        let token = OwnedHandle::from_raw_handle(token);
        if GetTokenInformation(
            token.as_raw_handle(),
            TokenIntegrityLevel,
            buffer.as_mut_ptr().cast(),
            size_of_val(&buffer) as u32,
            &mut length,
        ) == 0
            || (length as usize) < size_of::<TOKEN_MANDATORY_LABEL>()
        {
            return None;
        }
        let sid = (*buffer.as_ptr().cast::<TOKEN_MANDATORY_LABEL>()).Label.Sid;
        if IsValidSid(sid) == 0 {
            return None;
        }
        let last = u32::from(*GetSidSubAuthorityCount(sid)).checked_sub(1)?;
        Some(*GetSidSubAuthority(sid, last))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn our_own_rights_are_enough_for_us_and_an_unknown_process_is_unknown() {
        assert_eq!(permitted(std::process::id()), Some(true));
        assert_eq!(permitted(0), None);
        // Process numbers are multiples of four.
        assert_eq!(permitted(3), None);
    }
}
