//! Native x64 libraries shared by Windows setup and both Doctor paths.
//! Read metadata only. The speech loader verifies the pinned hashes on use.
use std::{fs, path::Path};

pub(crate) const DLLS: &[(&str, u64)] = &[
    ("windows-speech/lib/sherpa-onnx-c-api.dll", 5_864_960),
    ("windows-speech/lib/onnxruntime.dll", 17_799_168),
];

fn plain(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
        meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0
    }
    #[cfg(not(windows))]
    {
        !meta.is_symlink()
    }
}

pub(crate) fn installed(bridge: &Path) -> bool {
    ["windows-speech", "windows-speech/lib"]
        .iter()
        .all(|path| fs::symlink_metadata(bridge.join(path)).is_ok_and(|m| m.is_dir() && plain(&m)))
        && DLLS.iter().all(|&(file, size)| {
            fs::symlink_metadata(bridge.join(file)).is_ok_and(|m| m.is_file() && plain(&m) && m.len() == size)
        })
}
