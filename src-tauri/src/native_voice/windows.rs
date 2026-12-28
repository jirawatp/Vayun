//! Windows speech ABI 1, voice-policy ABI 3 and budget ABI 1. Speech
//! instances are created, used and freed on the one worker that owns them.
use super::cloud::{Activity, Detector};
use super::{Recognizer, FRAME};
use std::ffi::{c_void, CStr, OsString};
use std::fs::{self, File, OpenOptions};
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Component, Path, PathBuf, Prefix};
use std::ptr::{null, null_mut};
use windows_sys::Win32::{
    Foundation::{FreeLibrary, HMODULE},
    Storage::FileSystem::{GetDriveTypeW, FILE_ATTRIBUTE_REPARSE_POINT, FILE_SHARE_READ},
    System::LibraryLoader::{
        GetModuleFileNameW, GetModuleHandleW, GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32,
    },
};

const ASR: &str = "sherpa-onnx-x-asr-160ms-streaming-zipformer-transducer-zh-en-int8-2026-06-05";
const VAD: &str = "silero_vad.onnx";
const ADAPTER: &str = "openskydive_bridge/vayun_speech.dll";
const API: &str = "windows-speech/lib/sherpa-onnx-c-api.dll";
const SILERO: u32 = 2;
const END_BLOCKS: u32 = 25; // 500 ms, matching speech_detect.py
const MAX_BLOCKS: usize = 600; // Never keep a recognizer growing on endless speech.

fn local(path: &Path) -> Option<()> {
    let mut parts = path.components();
    let Component::Prefix(prefix) = parts.next()? else {
        return None;
    };
    let (Prefix::Disk(letter) | Prefix::VerbatimDisk(letter)) = prefix.kind() else {
        return None;
    };
    if parts.next()? != Component::RootDir {
        return None;
    }
    let drive = [u16::from(letter), 58, 92, 0];
    // SAFETY: NUL-terminated drive root. Require DRIVE_FIXED before any
    // filesystem access. A mapped network share is not a local model.
    if unsafe { GetDriveTypeW(drive.as_ptr()) } != 3 {
        return None;
    }
    let mut checked = PathBuf::from(prefix.as_os_str());
    checked.push(r"\");
    for part in parts {
        let Component::Normal(name) = part else { return None };
        let text = name.to_str()?;
        if text.contains([':', '\0']) || text.ends_with([' ', '.']) {
            return None;
        }
        checked.push(name);
        let info = fs::symlink_metadata(&checked).ok()?;
        if info.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return None;
        }
    }
    Some(())
}

fn pin(path: &Path) -> Option<File> {
    local(path)?;
    let file = OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .open(path)
        .ok()?;
    let info = file.metadata().ok()?;
    (info.is_file() && info.len() > 0 && info.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0).then_some(file)
}

fn model(bridge: &Path, key: &str, default: &str) -> Option<PathBuf> {
    let path = match std::env::var_os(key).filter(|v| !v.is_empty()) {
        Some(path) => bridge.join(path),
        None => {
            let profile = std::env::var_os("USERPROFILE").filter(|v| !v.is_empty()).or_else(|| {
                let mut drive = std::env::var_os("HOMEDRIVE")?;
                drive.push(std::env::var_os("HOMEPATH")?);
                Some(drive)
            })?;
            PathBuf::from(profile).join(".cache/vayun/voice").join(default)
        }
    };
    local(&path)?;
    Some(path)
}

fn check_models(folder: &Path) -> Option<Vec<File>> {
    // The DLL selects the first int8 (then other) ONNX file for each
    // transducer component. Pin all possible candidates through creation.
    let tokens = pin(&folder.join("tokens.txt"))?;
    let mut bytes = tokens.metadata().ok()?.len();
    if bytes > 16 * 1024 * 1024 {
        return None;
    }
    let mut files = vec![tokens];
    let mut components = [false; 3];
    for (i, entry) in fs::read_dir(folder).ok()?.enumerate() {
        if i >= 4096 {
            return None;
        }
        let path = entry.ok()?.path();
        if path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("onnx")) {
            let name = path.file_name()?.to_str()?.to_lowercase();
            for (index, stem) in ["encoder", "decoder", "joiner"].iter().enumerate() {
                if name.starts_with(*stem) {
                    components[index] = true;
                }
            }
            if files.len() >= 32 {
                return None;
            }
            let file = pin(&path)?;
            bytes = bytes.checked_add(file.metadata().ok()?.len())?;
            if bytes > 512 * 1024 * 1024 {
                return None;
            }
            files.push(file);
        }
    }
    components.into_iter().all(|present| present).then_some(files)
}

struct Installed {
    folder: PathBuf,
    vad: PathBuf,
    _files: Vec<File>,
}

/// The packaged adapter, its two runtime libraries and the Silero model,
/// held open against replacement while they are in use.
fn vad_files(bridge: &Path) -> Option<(PathBuf, Vec<File>)> {
    if !cfg!(target_arch = "x86_64") {
        return None;
    }
    local(bridge)?;
    if !crate::speech_resources::installed(bridge) {
        return None;
    }
    let vad = model(bridge, "VAYUN_VAD_MODEL", VAD)?;
    let detector = pin(&vad)?;
    if detector.metadata().ok()?.len() > 16 * 1024 * 1024 {
        return None;
    }
    Some((vad, vec![detector, pin(&bridge.join(ADAPTER))?]))
}

fn installed(bridge: &Path) -> Option<Installed> {
    let (vad, mut files) = vad_files(bridge)?;
    let folder = model(bridge, "VAYUN_VOICE_MODEL", ASR)?;
    files.extend(check_models(&folder)?);
    Some(Installed {
        folder,
        vad,
        _files: files,
    })
}

/// Metadata and readable files only, like [`models_ready`]. A spoken cloud
/// conversation needs the detector, not the local command recognizer.
pub(super) fn vad_ready(bridge: &Path) -> bool {
    vad_files(bridge).is_some()
}

/// Metadata and readable files only. Loading and hash/version checks
/// belong to an explicitly requested local session, never a status poll.
pub(crate) fn models_ready(bridge: &Path) -> bool {
    installed(bridge).is_some()
}

struct Module(HMODULE);

fn same_module(handle: HMODULE, path: &Path) -> bool {
    let mut name = vec![0_u16; 32768];
    // SAFETY: writable buffer with the exact capacity supplied.
    let n = unsafe { GetModuleFileNameW(handle, name.as_mut_ptr(), name.len() as u32) } as usize;
    n != 0 && n < name.len() && fs::canonicalize(OsString::from_wide(&name[..n])).is_ok_and(|loaded| loaded == path)
}

impl Module {
    fn load(path: &Path) -> Option<Self> {
        let _file = pin(path)?;
        let path = fs::canonicalize(path).ok()?;
        let name: Vec<_> = path.file_name()?.encode_wide().chain([0]).collect();
        // SAFETY: fixed, terminated file name. This reference is borrowed.
        let prior = unsafe { GetModuleHandleW(name.as_ptr()) };
        if !prior.is_null() && !same_module(prior, &path) {
            return None;
        }
        let full: Vec<_> = path.as_os_str().encode_wide().chain([0]).collect();
        // SAFETY: the launcher supplies the bridge root. Load only its
        // adapter by absolute name. Resolve dependencies from System32.
        let handle = unsafe { LoadLibraryExW(full.as_ptr(), null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32) };
        if handle.is_null() {
            return None;
        }
        let module = Self(handle);
        same_module(handle, &path).then_some(module)
    }

    unsafe fn symbol<T: Copy>(&self, name: &CStr) -> Option<T> {
        // SAFETY: the caller supplies the exact ABI type of this export
        // and keeps this module alive for all uses of that pointer.
        let ptr = unsafe { GetProcAddress(self.0, name.as_ptr().cast()) }?;
        if std::mem::size_of::<T>() != std::mem::size_of_val(&ptr) {
            return None;
        }
        Some(unsafe { std::mem::transmute_copy(&ptr) })
    }
}

impl Drop for Module {
    fn drop(&mut self) {
        // SAFETY: release exactly one successful LoadLibraryExW.
        unsafe { FreeLibrary(self.0) };
    }
}

// Layouts from native/speech/src/abi.rs, never exposed to app commands.
#[repr(C)]
struct Edge {
    at_ms: u64,
    kind: u32,
    size: u32,
    preroll: *const u8,
}

#[repr(C)]
struct Batch {
    speech_s: f64,
    speaking: u32,
    voiced_now: u32,
    continuation: u32,
    count: u32,
    events: *const Edge,
}

#[repr(C)]
struct Text {
    data: *const u8,
    size: usize,
}

type Handle = *mut c_void;
type Version = unsafe extern "C" fn() -> u32;
type Listen = unsafe extern "C" fn(u32, *const u8, usize, *const u8, usize) -> Handle;
type Recognize = unsafe extern "C" fn(*const u8, usize, *const u8, usize) -> Handle;
type Feed = unsafe extern "C" fn(Handle, *const u8, usize, u32, u32, *mut Batch) -> u32;
type Step = unsafe extern "C" fn(Handle, u32, *const u8, usize, *mut Text) -> u32;
type Free = unsafe extern "C" fn(Handle);
type Query = unsafe extern "C" fn(u32, u32, *const u8, usize, *mut u8, usize) -> i32;

struct Speech {
    listener: Handle,
    recognizer: Handle,
    feed: Feed,
    step: Step,
    query: Query,
    listener_free: Free,
    recognizer_free: Free,
    blocks: usize,
    _module: Module,
}

pub(super) fn open(bridge: &Path) -> Option<Box<dyn Recognizer>> {
    let files = installed(bridge)?;
    let dll = bridge.join(API);
    let dll = dll.to_str()?.as_bytes();
    let vad = files.vad.to_str()?.as_bytes();
    let folder = files.folder.to_str()?.as_bytes();
    let module = Module::load(&bridge.join(ADAPTER))?;
    // SAFETY: ABI 1 listener and recognizer, ABI 3 voice policy. Resolve
    // all exports before allocating either handle. UTF-8 paths are borrowed
    // for one call. Both constructors verify the two pinned runtime DLLs
    // and sherpa-onnx version before creating their single-threaded models.
    unsafe {
        if module.symbol::<Version>(c"vayun_speech_abi")?() != 1
            || module.symbol::<Version>(c"vayun_voice_policy_abi")?() != 3
        {
            return None;
        }
        let listen: Listen = module.symbol(c"vayun_listener_new")?;
        let recognize: Recognize = module.symbol(c"vayun_recognizer_new")?;
        let mut speech = Speech {
            listener: null_mut(),
            recognizer: null_mut(),
            feed: module.symbol(c"vayun_listener_feed")?,
            step: module.symbol(c"vayun_recognizer_step")?,
            query: module.symbol(c"vayun_voice_query_v3")?,
            listener_free: module.symbol(c"vayun_listener_free")?,
            recognizer_free: module.symbol(c"vayun_recognizer_free")?,
            blocks: 0,
            _module: module,
        };
        speech.listener = listen(SILERO, dll.as_ptr(), dll.len(), vad.as_ptr(), vad.len());
        if speech.listener.is_null() {
            return None;
        }
        speech.recognizer = recognize(dll.as_ptr(), dll.len(), folder.as_ptr(), folder.len());
        if speech.recognizer.is_null() {
            return None;
        }
        Some(Box::new(speech))
    }
}

impl Drop for Speech {
    fn drop(&mut self) {
        // SAFETY: both handles belong exclusively to this worker, including
        // when just the first constructor succeeded. Module drops last.
        unsafe {
            if !self.recognizer.is_null() {
                (self.recognizer_free)(self.recognizer);
            }
            if !self.listener.is_null() {
                (self.listener_free)(self.listener);
            }
        }
    }
}

impl Speech {
    fn step(&mut self, op: u32, pcm: &[u8]) -> Option<bool> {
        let mut result = Text { data: null(), size: 0 };
        // SAFETY: exclusive live recognizer, one borrowed input block, one
        // writable result. Query operation 1 accepts only a single UTF-8
        // utterance, before the next call can invalidate its text.
        unsafe {
            if (self.step)(self.recognizer, op, pcm.as_ptr(), pcm.len(), &mut result) != 1 {
                return None;
            }
            if result.size == 0 {
                return Some(false);
            }
            if op == 0 || result.size > 64 * 1024 || result.data.is_null() {
                return None;
            }
            match (self.query)(1, 0, result.data, result.size, null_mut(), 0) {
                0 => Some(false),
                1 => Some(true),
                _ => None,
            }
        }
    }
}

impl Recognizer for Speech {
    fn hear(&mut self, frame: &[u8; FRAME]) -> Option<bool> {
        let mut batch = Batch {
            speech_s: 0.0,
            speaking: 0,
            voiced_now: 0,
            continuation: 0,
            count: 0,
            events: null(),
        };
        // SAFETY: exclusive listener, exactly one 20 ms frame and one
        // writable batch. A single block produces at most one edge.
        let ok = unsafe { (self.feed)(self.listener, frame.as_ptr(), FRAME, END_BLOCKS, 0, &mut batch) };
        if ok != 1 || batch.count > 1 || batch.speaking > 1 {
            return None;
        }
        let mut ending = false;
        if batch.count == 1 {
            // SAFETY: the edge and its preroll belong to the listener until
            // the next feed/free. The separate recognizer never mutates it.
            let edge = unsafe { batch.events.as_ref()? };
            match edge.kind {
                1 if self.blocks == 0 && batch.speaking == 1 => {
                    let len = edge.size as usize;
                    if !(2 * FRAME..=15 * FRAME).contains(&len) || !len.is_multiple_of(FRAME) || edge.preroll.is_null()
                    {
                        return None;
                    }
                    self.step(0, &[])?;
                    self.blocks = len / FRAME;
                    // SAFETY: bounded listener-owned preroll includes this
                    // frame. Never feed the onset block to ASR a second time.
                    let pcm = unsafe { std::slice::from_raw_parts(edge.preroll, len) };
                    return self.step(1, pcm);
                }
                2 if self.blocks != 0 && batch.speaking == 0 => ending = true,
                // Silero alone cannot produce a tentative/cancelled onset.
                _ => return None,
            }
        } else if (batch.speaking == 1) != (self.blocks != 0) {
            return None;
        }
        if self.blocks == 0 {
            return Some(false);
        }
        self.blocks += 1;
        if self.blocks > MAX_BLOCKS {
            return None;
        }
        let hold = self.step(1, frame)?;
        if ending {
            self.blocks = 0;
            return Some(self.step(2, &[])? || hold);
        }
        Some(hold)
    }
}

/// Silero alone: where an utterance starts and ends, and nothing about its
/// words. Created, used and freed on one conversation's thread.
pub(super) struct Vad {
    listener: Handle,
    feed: Feed,
    free: Free,
    speaking: bool,
    _module: Module,
}

pub(super) fn open_vad(bridge: &Path) -> Option<Vad> {
    let (vad, _files) = vad_files(bridge)?;
    let dll = bridge.join(API);
    let dll = dll.to_str()?.as_bytes();
    let vad = vad.to_str()?.as_bytes();
    let module = Module::load(&bridge.join(ADAPTER))?;
    // SAFETY: ABI 1 listener. Resolve every export before allocating the
    // handle. Both UTF-8 paths are borrowed for one call, which verifies the
    // pinned runtime libraries and their version before it loads the model.
    unsafe {
        if module.symbol::<Version>(c"vayun_speech_abi")?() != 1 {
            return None;
        }
        let listen: Listen = module.symbol(c"vayun_listener_new")?;
        let feed: Feed = module.symbol(c"vayun_listener_feed")?;
        let free: Free = module.symbol(c"vayun_listener_free")?;
        let listener = listen(SILERO, dll.as_ptr(), dll.len(), vad.as_ptr(), vad.len());
        if listener.is_null() {
            return None;
        }
        Some(Vad {
            listener,
            feed,
            free,
            speaking: false,
            _module: module,
        })
    }
}

impl Drop for Vad {
    fn drop(&mut self) {
        // SAFETY: one live handle, freed once and before its module.
        unsafe { (self.free)(self.listener) };
    }
}

impl Detector for Vad {
    fn feed(&mut self, frame: &[u8; FRAME]) -> Option<Activity> {
        let mut batch = Batch {
            speech_s: 0.0,
            speaking: 0,
            voiced_now: 0,
            continuation: 0,
            count: 0,
            events: null(),
        };
        // SAFETY: exclusive listener, exactly one 20 ms frame and one
        // writable batch. A single block produces at most one edge.
        let ok = unsafe { (self.feed)(self.listener, frame.as_ptr(), FRAME, END_BLOCKS, 0, &mut batch) };
        if ok != 1 || batch.count > 1 || batch.speaking > 1 {
            return None;
        }
        let before = std::mem::replace(&mut self.speaking, batch.speaking == 1);
        if batch.count == 0 {
            return match (before, self.speaking) {
                (false, false) => Some(Activity::Quiet),
                (true, true) => Some(Activity::Speech),
                _ => None, // speech never changes without an edge
            };
        }
        // SAFETY: the edge and its preroll belong to the listener until the
        // next feed or free. Both are copied before this call returns.
        let edge = unsafe { batch.events.as_ref()? };
        match edge.kind {
            1 if !before && self.speaking => {
                let len = edge.size as usize;
                if !(2 * FRAME..=15 * FRAME).contains(&len) || !len.is_multiple_of(FRAME) || edge.preroll.is_null() {
                    return None;
                }
                // SAFETY: bounded listener-owned preroll, including this frame.
                Some(Activity::Start(
                    unsafe { std::slice::from_raw_parts(edge.preroll, len) }.to_vec(),
                ))
            }
            2 if before && !self.speaking => Some(Activity::End),
            _ => None,
        }
    }
}

type BudgetNew = unsafe extern "C" fn(*const u8, usize) -> Handle;
type BudgetRead = unsafe extern "C" fn(Handle, f64, f64, *mut f64) -> f64;
type BudgetAdd = unsafe extern "C" fn(Handle, f64, f64, f64) -> i32;

/// The hourly spending file every voice on this computer shares
/// (native/speech/src/budget.rs, ABI 1). Amounts and times only.
pub(super) struct Ledger {
    book: Handle,
    read: BudgetRead,
    add: BudgetAdd,
    free: Free,
    /// A charge that could not be recorded grants no further credit.
    broken: bool,
    _module: Module,
}

// SAFETY: the handle is plain data with no thread affinity (a path and a
// list of amounts). Every call takes `&mut self`, which serializes them.
unsafe impl Send for Ledger {}

pub(super) fn open_ledger(bridge: &Path, file: &Path) -> Option<Ledger> {
    local(bridge)?;
    let file = file.to_str()?.as_bytes();
    let module = Module::load(&bridge.join(ADAPTER))?;
    // SAFETY: budget ABI 1. Resolve every export before allocating. The path
    // is borrowed for one call, which refuses one that is not absolute.
    unsafe {
        if module.symbol::<Version>(c"vayun_budget_abi")?() != 1 {
            return None;
        }
        let open: BudgetNew = module.symbol(c"vayun_budget_new")?;
        let read: BudgetRead = module.symbol(c"vayun_budget_read")?;
        let add: BudgetAdd = module.symbol(c"vayun_budget_add")?;
        let free: Free = module.symbol(c"vayun_budget_free")?;
        let book = open(file.as_ptr(), file.len());
        if book.is_null() {
            return None;
        }
        Some(Ledger {
            book,
            read,
            add,
            free,
            broken: false,
            _module: module,
        })
    }
}

/// Seconds since 1970 and since this computer started, as every writer of
/// the file counts them.
fn clock() -> Option<(f64, f64)> {
    let wall = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?
        .as_secs_f64();
    // SAFETY: takes no argument and only reads the system's tick count.
    let ticks = unsafe { windows_sys::Win32::System::SystemInformation::GetTickCount64() };
    Some((wall, ticks as f64 / 1000.0))
}

impl Ledger {
    /// The last hour's spend and its last charge, or None when unknown.
    pub(super) fn hour(&mut self) -> Option<(f64, f64)> {
        if self.broken {
            return None;
        }
        let (wall, mono) = clock()?;
        let mut last = f64::INFINITY;
        // SAFETY: exclusive live handle and one writable, initialized output.
        let spent = unsafe { (self.read)(self.book, wall, mono, &mut last) };
        let known = |usd: f64| usd.is_finite() && usd >= 0.0;
        (known(spent) && known(last)).then_some((spent, last))
    }

    pub(super) fn charge(&mut self, usd: f64) {
        // SAFETY: exclusive live handle and plain numbers.
        let kept = clock().is_some_and(|(wall, mono)| unsafe { (self.add)(self.book, wall, mono, usd) } == 1);
        self.broken |= !kept;
    }
}

impl Drop for Ledger {
    fn drop(&mut self) {
        // SAFETY: one live handle, freed once and before its module.
        unsafe { (self.free)(self.book) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_without_the_packaged_speech_files_opens_no_detector_or_ledger() {
        let folder = tempfile::tempdir().unwrap();
        let bridge = folder.path();
        assert!(!vad_ready(bridge) && !models_ready(bridge));
        assert!(open_vad(bridge).is_none());
        let file = bridge.join("spend.jsonl");
        assert!(open_ledger(bridge, &file).is_none());
        assert!(!file.exists());
        assert!(!vad_ready(Path::new("relative")) && open_vad(Path::new("relative")).is_none());
    }

    #[test]
    fn the_ledger_clock_counts_seconds_forward() {
        let (first, second) = (clock().unwrap(), clock().unwrap());
        assert!(first.0 > 1.0e9 && first.1 > 0.0);
        assert!(second.1 >= first.1);
    }
}
