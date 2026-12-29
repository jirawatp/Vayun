//! Native x64 libraries shared by voice, its setup and the doctor.
//! Read metadata only. The speech loader verifies the pinned hashes on use.
use std::os::windows::fs::MetadataExt;
use std::{fs, path::Path};
use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;

pub(crate) const DLLS: &[(&str, u64)] = &[
    ("windows-speech/lib/sherpa-onnx-c-api.dll", 5_864_960),
    ("windows-speech/lib/onnxruntime.dll", 17_799_168),
];

fn plain(meta: &fs::Metadata) -> bool {
    meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0
}

pub(crate) fn installed(dir: &Path) -> bool {
    ["windows-speech", "windows-speech/lib"]
        .iter()
        .all(|path| fs::symlink_metadata(dir.join(path)).is_ok_and(|m| m.is_dir() && plain(&m)))
        && DLLS.iter().all(|&(file, size)| {
            fs::symlink_metadata(dir.join(file)).is_ok_and(|m| m.is_file() && plain(&m) && m.len() == size)
        })
}
