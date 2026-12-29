//! The cache must stay under the selected local user profile. Keep directory
//! handles open without delete sharing for the lifetime of each operation.
use super::{Layout, ASR, BUSY, DISK, UNSAFE};
use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::ErrorKind;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Component, Path, Prefix};
use windows_sys::Win32::Storage::FileSystem::{
    MoveFileW, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ,
    FILE_SHARE_WRITE,
};

fn reparse(metadata: &fs::Metadata) -> bool {
    metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
}

pub(super) fn pin_dir(path: &Path) -> Result<File, String> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .open(path)
        .map_err(|_| DISK)?;
    let metadata = file.metadata().map_err(|_| DISK)?;
    if reparse(&metadata) || !metadata.is_dir() {
        return Err(UNSAFE.into());
    }
    Ok(file)
}

pub(super) fn lock(layout: &Layout) -> Result<Vec<File>, String> {
    let mut dir = layout.profile.clone();
    let Some(Component::Prefix(drive)) = dir.components().next() else {
        return Err(UNSAFE.into());
    };
    if !matches!(drive.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_)) {
        return Err(UNSAFE.into());
    }
    let mut held = vec![pin_dir(&dir)?];
    for name in [".cache", "vayun", "voice"] {
        dir.push(name);
        match fs::create_dir(&dir) {
            Ok(()) => {}
            Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
            Err(_) => return Err(DISK.into()),
        }
        held.push(pin_dir(&dir)?);
    }
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .open(dir.join("download.lock"))
        .map_err(|_| DISK)?;
    let metadata = file.metadata().map_err(|_| DISK)?;
    if reparse(&metadata) || !metadata.is_file() {
        return Err(UNSAFE.into());
    }
    // The lock covers the whole file, so also the first byte, which an older
    // version of Vayun locks, even on an empty file. Closing the handle releases it on all exits.
    file.try_lock().map_err(|error| match error {
        TryLockError::WouldBlock => BUSY,
        TryLockError::Error(_) => DISK,
    })?;
    held.push(file);
    Ok(held)
}

pub(super) fn new_file(path: &Path) -> Result<File, String> {
    OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .share_mode(0)
        .open(path)
        .map_err(|_| DISK.into())
}

// Publishing cannot overwrite a concurrently created model or a user's file.
fn move_new(from: &Path, to: &Path) -> Result<(), String> {
    let wide = |path: &Path| path.as_os_str().encode_wide().chain([0]).collect::<Vec<u16>>();
    let (from, to) = (wide(from), wide(to));
    // SAFETY: both NUL-terminated buffers are live for this synchronous call.
    // MoveFileW fails if the target exists. Both names belong to the same cache.
    if unsafe { MoveFileW(from.as_ptr(), to.as_ptr()) } == 0 {
        return Err(DISK.into());
    }
    Ok(())
}

fn within(path: &Path, dir: &Path) -> bool {
    path.ancestors()
        .any(|p| p.as_os_str().eq_ignore_ascii_case(dir.as_os_str()))
}

// Return true only for a partial default ASR directory that can be moved
// aside. Call under the shared cache lock before any transfer and again
// before publishing, since files may change while a download is in flight.
pub(super) fn preflight(layout: &Layout, name: &str) -> Result<bool, String> {
    let target = layout.folder().join(name);
    let metadata = match fs::symlink_metadata(&target) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(false),
        Err(_) => return Err(DISK.into()),
    };
    if name != ASR
        || reparse(&metadata)
        || !metadata.is_dir()
        || layout.overrides[0].is_some()
        || !matches!(fs::symlink_metadata(target.join("tokens.txt")), Err(e) if e.kind() == ErrorKind::NotFound)
    {
        return Err(UNSAFE.into());
    }
    if let Some(vad) = &layout.overrides[1] {
        // A user-supplied VAD elsewhere does not prevent repair. A VAD
        // inside the ASR folder, including a path aliased into it, must stay
        // reachable at its original name. Refuse any ambiguous result.
        let model = fs::canonicalize(&target).map_err(|_| UNSAFE)?;
        let real_vad = fs::canonicalize(vad).map_err(|_| UNSAFE)?;
        let file = fs::symlink_metadata(vad).map_err(|_| UNSAFE)?;
        if !file.is_file() || reparse(&file) || within(vad, &target) || within(&real_vad, &model) {
            return Err(UNSAFE.into());
        }
    }
    Ok(true)
}

pub(super) fn publish(layout: &Layout, work: &Path, name: &str) -> Result<(), String> {
    let root = layout.folder();
    let target = root.join(name);
    let source = work.join(name);
    if !preflight(layout, name)? {
        return move_new(&source, &target);
    }
    // An old interrupted ASR extraction can include files the user wants.
    // Preserve it outside the disposable working directory and restore it on
    // a failed publish. Never recursively erase an existing model directory.
    let mut backup = std::ffi::OsString::from("preserved-");
    backup.push(work.file_name().ok_or(UNSAFE)?);
    let previous = root.join(backup);
    move_new(&target, &previous)?;
    if let Err(error) = move_new(&source, &target) {
        let _ = move_new(&previous, &target);
        return Err(error);
    }
    Ok(())
}
