//! Windows transport for the existing OSSS v2 reader. No process launch,
//! window selection, capture or fallback. Only a caller-owned read scope can
//! supply the expected target, the mapping name and the liveness check.

use super::{latest, After, Error, Frame, Mapping, Target};
#[cfg(feature = "native-runtime")]
use ::windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
use serde::Deserialize;
use std::{
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    ptr,
    sync::atomic::{fence, Ordering},
};
use windows_sys::Win32::System::Memory::{
    MapViewOfFile, OpenFileMappingW, UnmapViewOfFile, FILE_MAP_READ, MEMORY_MAPPED_VIEW_ADDRESS,
};

/// The clock of every time in the mapping: `QueryPerformanceCounter` in
/// nanoseconds, the same for all processes. Both sides use this function.
#[cfg(feature = "native-runtime")]
pub(crate) fn now_ns() -> u64 {
    let (mut count, mut frequency) = (0i64, 0i64);
    // SAFETY: two exclusive, valid integers. Neither call can fail.
    unsafe {
        let _ = QueryPerformanceCounter(&mut count);
        let _ = QueryPerformanceFrequency(&mut frequency);
    }
    (count as u128 * 1_000_000_000 / frequency.max(1) as u128) as u64
}

/// Generate this before starting the producer. Never open a name chosen by
/// its stdout. Reusing a mapping from a previous read is unsupported.
pub(crate) struct LocalName(String);

impl LocalName {
    pub(crate) fn new() -> Result<Self, Error> {
        let mut random = [0; 16];
        getrandom::fill(&mut random).map_err(|_| Error::Unavailable)?;
        let nonce = u128::from_le_bytes(random);
        Ok(Self(format!("Local\\osss{}_{nonce:032x}", std::process::id())))
    }

    pub(crate) fn as_str(&self) -> &str {
        &self.0
    }

    fn wide(&self) -> Vec<u16> {
        self.0.encode_utf16().chain([0]).collect()
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Ready {
    ready: bool,
    shm: String,
    size: usize,
    width: u32,
    height: u32,
    pid: u32,
    display: u32,
    fps: u32,
    source: String,
    mode: String,
    window: u32,
    capture_time: bool,
}

struct View(MEMORY_MAPPED_VIEW_ADDRESS);

impl Drop for View {
    fn drop(&mut self) {
        // SAFETY: the sole owner of the successfully mapped view.
        unsafe { UnmapViewOfFile(self.0) };
    }
}

pub(crate) struct Reader<'a> {
    view: View,
    length: usize,
    target: Target,
    active: Box<dyn Fn() -> bool + 'a>,
}

impl<'a> Reader<'a> {
    /// The owner must bound the handshake line while reading the pipe,
    /// supply the PID from its child handle and keep checking child lifetime,
    /// consent, window identity, visibility and deadline through active().
    pub(crate) fn open(
        target: Target,
        name: &LocalName,
        fps: u32,
        line: &[u8],
        active: impl Fn() -> bool + 'a,
    ) -> Result<Self, Error> {
        let (_, _, length) = target.bounds()?;
        if !active() {
            return Err(Error::Unavailable);
        }
        if line.len() > 2048 || !line.ends_with(b"\n") || line[..line.len() - 1].contains(&b'\n') {
            return Err(Error::Layout);
        }
        let ready: Ready = serde_json::from_slice(line).map_err(|_| Error::Layout)?;
        if !ready.ready
            || ready.shm != name.as_str()
            || ready.pid != target.helper_pid
            || ready.window != target.hwnd
            || ready.width != target.width
            || ready.height != target.height
            || ready.size != length
            || ready.display != 0
            || ready.mode != "region"
            || ready.source != "windows.graphics.capture"
            || !ready.capture_time
            || !(1..=240).contains(&fps)
            || ready.fps != fps
        {
            return Err(Error::TargetChanged);
        }

        let wide = name.wide();
        if !active() {
            return Err(Error::Unavailable);
        }
        // SAFETY: terminated local name. The handle is non-inheritable and
        // read-only. Opening never creates a missing section.
        let raw = unsafe { OpenFileMappingW(FILE_MAP_READ, 0, wide.as_ptr()) };
        if raw.is_null() {
            return Err(Error::Unavailable);
        }
        // SAFETY: a new valid mapping handle, transferred exactly once.
        let handle = unsafe { OwnedHandle::from_raw_handle(raw) };
        // SAFETY: the size comes from the approved dimensions, never the pipe.
        let mapped = unsafe { MapViewOfFile(handle.as_raw_handle(), FILE_MAP_READ, 0, 0, length) };
        if mapped.Value.is_null() {
            return Err(Error::Unavailable);
        }
        // The view itself pins the section after this local handle closes.
        let mut reader = Self {
            view: View(mapped),
            length,
            target,
            active: Box::new(active),
        };
        target.layout(&mut reader)?;
        Ok(reader)
    }

    pub(crate) fn next(
        &mut self,
        after: After,
        previous: Option<Frame>,
        now_ns: impl FnOnce() -> u64,
    ) -> Result<Frame, Error> {
        let target = self.target;
        let frame = latest(self, target, after, previous, now_ns)?;
        (self.active)().then_some(frame).ok_or(Error::Unavailable)
    }

    fn source(&self, at: usize, len: usize) -> Option<*const u8> {
        if len == 0 || at.checked_add(len)? > self.length || !(self.active)() {
            return None;
        }
        Some(self.view.0.Value.cast::<u8>().wrapping_add(at))
    }

    /// Volatile loads of owned byte arrays only. The process on the other
    /// side can change these bytes. Never construct a reference to its pages.
    /// The decoder verifies both sequence locks after the copy.
    fn transfer(&self, at: usize, len: usize, mut append: impl FnMut(&[u8])) -> Option<()> {
        let start = self.source(at, len)?;
        let mut pos = 0;
        while len - pos >= 1024 {
            if pos & 0xffff == 0 && !(self.active)() {
                return None;
            }
            // SAFETY: in-range sub-block of the pinned view, byte alignment,
            // no invalid bit patterns. The temporary belongs to this process.
            let block = unsafe { ptr::read_volatile(start.wrapping_add(pos).cast::<[u8; 1024]>()) };
            append(&block);
            pos += block.len();
        }
        // All header fields and BGRA pixels are multiples of four bytes.
        while len - pos >= 4 {
            // SAFETY: same checked range and alignment as above.
            let word = unsafe { ptr::read_volatile(start.wrapping_add(pos).cast::<[u8; 4]>()) };
            append(&word);
            pos += word.len();
        }
        (pos == len && (self.active)()).then_some(())
    }
}

impl Mapping for Reader<'_> {
    fn byte_len(&self) -> usize {
        self.length
    }

    fn copy(&mut self, offset: usize, out: &mut [u8]) -> bool {
        let mut used = 0;
        self.transfer(offset, out.len(), |bytes| {
            out[used..used + bytes.len()].copy_from_slice(bytes);
            used += bytes.len();
        })
        .is_some()
    }

    fn pixels(&mut self, offset: usize, len: usize, out: &mut Vec<u8>) -> Option<()> {
        if !out.is_empty() || len > out.capacity() || len > super::MAX_FRAME {
            return None;
        }
        let result = self.transfer(offset, len, |bytes| out.extend_from_slice(bytes));
        if result.is_none() {
            out.clear();
        }
        result
    }

    fn counter(&mut self, offset: usize) -> Option<u64> {
        let address = self.source(offset, 8)?.cast::<u64>();
        if !address.is_aligned() {
            return None;
        }
        // SAFETY: aligned 64-bit reads are indivisible on 64-bit Windows.
        // Explicit fences order these reads with copies on either side of
        // the producer's own barriers. No atomic RMW on read-only memory.
        fence(Ordering::SeqCst);
        let value = unsafe { ptr::read_volatile(address) };
        fence(Ordering::SeqCst);
        Some(u64::from_le(value))
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::windows_fixture;
    use super::*;
    use serde_json::{json, Value};
    use std::cell::Cell;
    use windows_sys::Win32::{
        Foundation::{GetLastError, ERROR_ALREADY_EXISTS, INVALID_HANDLE_VALUE},
        System::Memory::{CreateFileMappingW, FILE_MAP_WRITE, PAGE_READWRITE},
    };

    /// The only writer is this test. No screen, window, pipe or helper.
    fn publish(name: &LocalName, data: &[u8]) -> OwnedHandle {
        let wide = name.wide();
        // SAFETY: create a small, pagefile-backed section with a fresh name.
        let raw = unsafe {
            CreateFileMappingW(
                INVALID_HANDLE_VALUE,
                ptr::null(),
                PAGE_READWRITE,
                0,
                u32::try_from(data.len()).unwrap(),
                wide.as_ptr(),
            )
        };
        let error = unsafe { GetLastError() };
        assert!(!raw.is_null());
        // SAFETY: a new valid handle, retained through the reader test.
        let owner = unsafe { OwnedHandle::from_raw_handle(raw) };
        assert_ne!(error, ERROR_ALREADY_EXISTS);
        // SAFETY: map exactly the new section, then release the only writable
        // view before opening the reader. No concurrent Rust writer.
        let mapped = unsafe { MapViewOfFile(owner.as_raw_handle(), FILE_MAP_WRITE, 0, 0, data.len()) };
        assert!(!mapped.Value.is_null());
        let writer = View(mapped);
        // SAFETY: the source and fresh view are disjoint, both data.len() bytes.
        unsafe { ptr::copy_nonoverlapping(data.as_ptr(), writer.0.Value.cast::<u8>(), data.len()) };
        owner
    }

    fn ready(name: &LocalName, target: Target, length: usize) -> Value {
        json!({
            "ready":true, "shm":name.as_str(), "size":length,
            "width":target.width, "height":target.height, "pid":target.helper_pid,
            "display":0, "fps":4, "source":"windows.graphics.capture",
            "mode":"region", "window":target.hwnd, "capture_time":true
        })
    }

    fn line(value: &Value) -> Vec<u8> {
        format!("{value}\n").into_bytes()
    }

    #[test]
    fn reads_the_named_section_and_releases_the_last_view() {
        let (target, after, now, data) = windows_fixture();
        let name = LocalName::new().unwrap();
        let owner = publish(&name, &data);
        let message = line(&ready(&name, target, data.len()));
        let mut reader = Reader::open(target, &name, 4, &message, || true).unwrap();
        drop(owner);
        assert_eq!(reader.counter(96), Some(5));
        assert_eq!(reader.counter(97), None);
        assert_eq!(reader.counter(usize::MAX), None);
        assert!(!reader.copy(data.len() - 3, &mut [0; 4]));
        assert!(reader.pixels(0, 16, &mut Vec::with_capacity(8)).is_none());
        let frame = reader.next(after, None, || now).unwrap();
        assert_eq!(frame.sequence, 5);
        assert_eq!(frame.bgra.len(), 18_564);
        assert!(frame.bgra.iter().all(|v| *v == 17));
        drop(reader);
        assert_eq!(
            Reader::open(target, &name, 4, &message, || true).err(),
            Some(Error::Unavailable)
        );
    }

    #[test]
    fn validates_ready_before_opening_even_a_missing_section() {
        let (target, _, _, data) = windows_fixture();
        let name = LocalName::new().unwrap();
        let good = ready(&name, target, data.len());
        let open = |line: &[u8]| Reader::open(target, &name, 4, line, || true).err();
        for (field, wrong) in [
            ("ready", json!(false)),
            ("shm", json!("other")),
            ("pid", json!(0)),
            ("window", json!(42)),
            ("size", json!(u64::MAX)),
            ("width", json!(0)),
            ("height", json!(0)),
            ("display", json!(1)),
            ("fps", json!(60)),
            ("mode", json!("window")),
            ("source", json!("synthetic")),
            ("capture_time", json!(false)),
        ] {
            let mut bad = good.clone();
            bad[field] = wrong;
            assert_eq!(open(&line(&bad)), Some(Error::TargetChanged), "{field}");
        }
        assert_eq!(open(b""), Some(Error::Layout));
        assert_eq!(open(&[b' '; 2049]), Some(Error::Layout));
        assert_eq!(open(good.to_string().as_bytes()), Some(Error::Layout));
        assert_eq!(open(&[line(&good), line(&good)].concat()), Some(Error::Layout));
        assert_eq!(open(&line(&good)), Some(Error::Unavailable));
    }

    #[test]
    fn refuses_truncated_or_rebound_section_despite_valid_ready() {
        let (target, _, _, mut data) = windows_fixture();
        data[116] ^= 1;
        for short in [true, false] {
            let name = LocalName::new().unwrap();
            let message = line(&ready(&name, target, data.len()));
            let _owner = publish(&name, if short { &data[..4096] } else { &data });
            let error = Reader::open(target, &name, 4, &message, || true).err();
            assert_eq!(
                error,
                Some(if short {
                    Error::Unavailable
                } else {
                    Error::TargetChanged
                })
            );
        }
    }

    #[test]
    fn revocation_before_mapping_during_copy_and_after_decode_discards_pixels() {
        let (target, after, now, data) = windows_fixture();
        let name = LocalName::new().unwrap();
        let _owner = publish(&name, &data);
        let message = line(&ready(&name, target, data.len()));
        let calls = Cell::new(0usize);
        let active = || {
            let remaining = calls.get();
            calls.set(remaining.saturating_sub(1));
            remaining != 0
        };
        assert_eq!(
            Reader::open(target, &name, 4, &message, active).err(),
            Some(Error::Unavailable)
        );
        calls.set(100);
        let mut reader = Reader::open(target, &name, 4, &message, active).unwrap();
        let mut out = Vec::with_capacity(18_564);
        calls.set(2);
        assert!(reader.pixels(49_152, 18_564, &mut out).is_none());
        assert!(out.is_empty());
        calls.set(100);
        let frame = reader.next(after, None, || {
            calls.set(0);
            now
        });
        assert_eq!(frame.err(), Some(Error::Unavailable));
    }
}
