//! Only the two checked PE files shipped by sherpa-onnx-core 2.0.4 x64.
//! Keep read-only handles open through loading. No search in the current
//! directory, PATH or a system-wide model provider.
use std::ffi::{CStr, OsString};
use std::fs::{self, File, OpenOptions};
use std::io::Read;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::path::Path;
use std::ptr::{null, null_mut};
use windows_sys::Win32::{
    Foundation::{FreeLibrary, HMODULE},
    Security::Cryptography::{
        BCryptCreateHash, BCryptDestroyHash, BCryptFinishHash, BCryptHashData, BCRYPT_HASH_HANDLE,
        BCRYPT_SHA256_ALG_HANDLE,
    },
    System::LibraryLoader::{
        GetModuleFileNameW, GetModuleHandleW, GetProcAddress, LoadLibraryExW,
        LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR, LOAD_LIBRARY_SEARCH_SYSTEM32,
    },
};

const SHERPA: &str = "sherpa-onnx-c-api.dll";
const ORT: &str = "onnxruntime.dll";
const API_HASH: &str = "ed3560d8abd22766f97c873c00e51701fa92be2a2b9a20646e21a8cde681fb6a";
const ORT_HASH: &str = "7f66f939a881baf4f46a2216496798edf4a1429878b646d12674aa62f27d8a25";
/// Both files together are 23 MB. Larger pieces do not hash faster.
const PIECE: usize = 256 * 1024;

#[cfg(test)]
thread_local! {
    /// The reads of this thread, and their bytes.
    static READS: std::cell::Cell<(usize, u64)> = const { std::cell::Cell::new((0, 0)) };
}

struct Hash(BCRYPT_HASH_HANDLE);
impl Drop for Hash {
    fn drop(&mut self) {
        // SAFETY: created successfully below, this object owns the state.
        unsafe { BCryptDestroyHash(self.0) };
    }
}

/// `buffer` is only what the file is read through.
fn checked(path: &Path, length: u64, expected: &str, buffer: &mut [u8]) -> Option<File> {
    let info = fs::symlink_metadata(path).ok()?;
    if !info.is_file() || info.file_attributes() & 0x400 != 0 || info.len() != length {
        return None;
    }
    let mut file = OpenOptions::new()
        .read(true)
        .share_mode(1)
        .open(path)
        .ok()?;
    if file.metadata().ok()?.len() != length {
        return None;
    }
    let mut state = null_mut();
    // SAFETY: the Windows 10 SHA-256 pseudo-handle is borrowed. BCrypt
    // allocates its internal state and receives one writable output handle.
    if unsafe {
        BCryptCreateHash(
            BCRYPT_SHA256_ALG_HANDLE,
            &mut state,
            null_mut(),
            0,
            null(),
            0,
            0,
        )
    } < 0
    {
        return None;
    }
    let hash = Hash(state);
    loop {
        let n = file.read(buffer).ok()?;
        #[cfg(test)]
        READS.set((READS.get().0 + 1, READS.get().1 + n as u64));
        if n == 0 {
            break;
        }
        // SAFETY: only initialized bytes within buffer are read during this call.
        if unsafe { BCryptHashData(hash.0, buffer.as_ptr(), n as u32, 0) } < 0 {
            return None;
        }
    }
    let mut bytes = [0u8; 32];
    // SAFETY: SHA-256 writes exactly 32 bytes on success.
    if unsafe { BCryptFinishHash(hash.0, bytes.as_mut_ptr(), 32, 0) } < 0 {
        return None;
    }
    let mut actual = String::with_capacity(64);
    for byte in bytes {
        use std::fmt::Write;
        write!(actual, "{byte:02x}").ok()?;
    }
    (actual == expected).then_some(file)
}

struct Module(HMODULE);

impl Drop for Module {
    fn drop(&mut self) {
        // SAFETY: we own exactly one reference from LoadLibraryExW.
        unsafe { FreeLibrary(self.0) };
    }
}

fn same_module(handle: HMODULE, path: &Path) -> bool {
    let mut buf = vec![0u16; 32768];
    // SAFETY: the module is loaded, and the buffer has the specified capacity.
    let n = unsafe { GetModuleFileNameW(handle, buf.as_mut_ptr(), buf.len() as u32) } as usize;
    if n == 0 || n >= buf.len() {
        return false;
    }
    fs::canonicalize(OsString::from_wide(&buf[..n])).is_ok_and(|loaded| loaded == path)
}

fn module(path: &Path) -> Option<Module> {
    let file = path.file_name()?;
    let name: Vec<u16> = file.encode_wide().chain([0]).collect();
    // Refuse a different version already mapped by another dependency.
    // SAFETY: name is terminated and contains a fixed file name.
    let prior = unsafe { GetModuleHandleW(name.as_ptr()) };
    if !prior.is_null() && !same_module(prior, path) {
        return None;
    }
    let full: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    // SAFETY: absolute canonical name, checked file held open by caller.
    let handle = unsafe {
        LoadLibraryExW(
            full.as_ptr(),
            null_mut(),
            LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32,
        )
    };
    if handle.is_null() {
        return None;
    }
    let owned = Module(handle);
    same_module(handle, path).then_some(owned)
}

pub(super) struct Library {
    // Rust drops fields in declaration order. Release the consumer first.
    api: Module,
    _ort: Module,
}

impl Library {
    pub(super) fn open(path: &Path) -> Option<Self> {
        if !cfg!(target_arch = "x86_64") || !path.is_absolute() || path.file_name()? != SHERPA {
            return None;
        }
        let dir = fs::canonicalize(path.parent()?).ok()?;
        let api = dir.join(SHERPA);
        let ort = dir.join(ORT);
        let mut buffer = vec![0; PIECE];
        let _api_file = checked(&api, 5_864_960, API_HASH, &mut buffer)?;
        let _ort_file = checked(&ort, 17_799_168, ORT_HASH, &mut buffer)?;
        drop(buffer);
        let ort = module(&ort)?;
        Some(Self {
            api: module(&api)?,
            _ort: ort,
        })
    }

    /// Caller must specify the exact C function pointer type from the
    /// pinned header and keep this library alive through the last use.
    pub(super) unsafe fn symbol<T: Copy>(&self, name: &'static [u8]) -> Option<T> {
        CStr::from_bytes_with_nul(name).ok()?;
        // SAFETY: live module and checked NUL-terminated name.
        let ptr = unsafe { GetProcAddress(self.api.0, name.as_ptr()) }?;
        if std::mem::size_of::<T>() != std::mem::size_of_val(&ptr) {
            return None;
        }
        // SAFETY: the caller supplies the matching function type.
        Some(unsafe { std::mem::transmute_copy(&ptr) })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_relative_path_or_alternate_library() {
        assert!(Library::open(Path::new(SHERPA)).is_none());
        assert!(Library::open(&std::env::temp_dir().join("different.dll")).is_none());
    }

    #[test]
    fn compares_exact_contents_and_size_before_loading() {
        let p = std::env::temp_dir().join(format!("vayun-speech-hash-{}.tmp", std::process::id()));
        let mut file = File::create_new(&p).unwrap();
        use std::io::Write;
        file.write_all(b"abc").unwrap();
        drop(file);
        let digest = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        for size in [1, 2, 3, PIECE] {
            let buffer = &mut vec![0; size][..];
            assert!(checked(&p, 3, digest, buffer).is_some());
            assert!(checked(&p, 2, digest, buffer).is_none());
            assert!(checked(&p, 3, API_HASH, buffer).is_none());
        }
        fs::remove_file(p).unwrap();
    }

    #[test]
    #[ignore = "requires a staged Windows C API library, no models"]
    fn the_whole_library_is_read_once_and_in_large_pieces() {
        let path = std::env::var_os("VAYUN_TEST_SPEECH_DLL").unwrap();
        let before = READS.get();
        let library = Library::open(Path::new(&path)).unwrap();
        let after = READS.get();
        assert_eq!(after.1 - before.1, 5_864_960 + 17_799_168);
        assert!(after.0 - before.0 <= 93, "{} reads", after.0 - before.0);
        drop(library);
    }
}
