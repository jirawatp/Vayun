//! The only caller is the Windows bridge adapter. It owns each opaque
//! pointer exclusively and serializes access, including destruction. Input
//! bytes and UTF-8 paths are borrowed for one call. Output arrays, audio
//! and text belong to the caller's handle until the next call or close.
use crate::{
    detector::{Detector, Edge, Kind},
    sherpa::{self, Spotter, Vad},
};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::Path;
use std::ptr::{null, null_mut};

const MAX_BYTES: usize = 1024 * 1024;

#[repr(C)]
struct SpeechEdge {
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
    events: *const SpeechEdge,
}

#[repr(C)]
struct Text {
    data: *const u8,
    size: usize,
}

struct Listener {
    detector: Detector,
    vad: Option<Vad>,
    events: Vec<Edge>,
    views: Vec<SpeechEdge>,
    failed: bool,
}

struct Recognizer {
    model: Spotter,
    samples: Vec<i16>,
    failed: bool,
}

pub(super) fn attempt<T>(run: impl FnOnce() -> Option<T>) -> Option<T> {
    catch_unwind(AssertUnwindSafe(run)).ok().flatten()
}

// SAFETY contract shared by every entry point: pointers are either null
// or valid, initialized buffers of the given lengths. Opaque handles come
// from the matching constructor and may be freed only once.
unsafe fn bytes<'a>(data: *const u8, size: usize) -> Option<&'a [u8]> {
    if size > MAX_BYTES || (size != 0 && data.is_null()) {
        return None;
    }
    if size == 0 {
        return Some(&[]);
    }
    // SAFETY: the caller guarantees a readable input for this call.
    Some(unsafe { std::slice::from_raw_parts(data, size) })
}

pub(super) unsafe fn path<'a>(data: *const u8, size: usize) -> Option<&'a Path> {
    // SAFETY: same input contract as bytes.
    let s = std::str::from_utf8(unsafe { bytes(data, size) }?).ok()?;
    let p = Path::new(s);
    (!s.contains('\0') && p.is_absolute()).then_some(p)
}

#[no_mangle]
extern "C" fn vayun_speech_abi() -> u32 {
    1
}

#[no_mangle]
unsafe extern "C" fn vayun_speech_check(dll: *const u8, size: usize) -> u32 {
    attempt(|| {
        // SAFETY: borrowed path supplied by the adapter.
        let dll = unsafe { path(dll, size) }?;
        let version = sherpa::version(dll)?;
        Some(u32::from(version.trim_start_matches('v') == "2.0.4"))
    })
    .unwrap_or(0)
}

#[no_mangle]
unsafe extern "C" fn vayun_listener_new(
    kind: u32,
    dll: *const u8,
    dll_size: usize,
    model: *const u8,
    model_size: usize,
) -> *mut Listener {
    attempt(|| {
        let kind = match kind {
            0 => Kind::Energy,
            1 => Kind::Floor,
            2 => Kind::Silero,
            3 => Kind::Either,
            4 => Kind::Confirm,
            _ => return None,
        };
        let vad = if matches!(kind, Kind::Energy | Kind::Floor) {
            if dll_size != 0 || model_size != 0 {
                return None;
            }
            None
        } else {
            // SAFETY: both strings remain valid until the constructor returns.
            let (dll, model) = unsafe { (path(dll, dll_size)?, path(model, model_size)?) };
            Some(Vad::new(dll, model)?)
        };
        Some(Box::into_raw(Box::new(Listener {
            detector: Detector::new(kind),
            vad,
            events: vec![],
            views: vec![],
            failed: false,
        })))
    })
    .unwrap_or(null_mut())
}

#[no_mangle]
unsafe extern "C" fn vayun_listener_feed(
    ptr: *mut Listener,
    data: *const u8,
    size: usize,
    end: u32,
    continuation: u32,
    out: *mut Batch,
) -> u32 {
    attempt(|| {
        if end == 0 || out.is_null() {
            return None;
        }
        // SAFETY: live unique handle, independent read-only byte string.
        let (listener, pcm) = unsafe { (ptr.as_mut()?, bytes(data, size)?) };
        if listener.failed {
            return None;
        }
        listener.failed = true;
        let Listener {
            detector,
            vad,
            events,
            views,
            ..
        } = listener;
        detector.set_end_blocks(end);
        detector.set_continuation_blocks(continuation);
        views.clear();
        events.clear();
        detector.feed(
            pcm,
            |block| vad.as_mut()?.voiced(block),
            |event| events.push(event),
        )?;
        for edge in events.iter() {
            let kind = match edge.kind {
                "start" => 1,
                "end" => 2,
                "cancel" => 3,
                _ => return None,
            };
            views.push(SpeechEdge {
                kind,
                at_ms: edge.at_ms,
                size: edge.preroll.len().try_into().ok()?,
                preroll: if edge.preroll.is_empty() {
                    null()
                } else {
                    edge.preroll.as_ptr()
                },
            });
        }
        let batch = Batch {
            speech_s: detector.speech_s(),
            speaking: detector.speaking().into(),
            voiced_now: detector.voiced_now().into(),
            continuation: detector.continuation_blocks(),
            count: views.len().try_into().ok()?,
            events: if views.is_empty() {
                null()
            } else {
                views.as_ptr()
            },
        };
        // SAFETY: caller holds one writable Batch, with no aliases to the handle.
        unsafe { out.write(batch) };
        listener.failed = false;
        Some(1)
    })
    .unwrap_or(0)
}

#[no_mangle]
unsafe extern "C" fn vayun_listener_free(ptr: *mut Listener) {
    if !ptr.is_null() {
        // SAFETY: one call per successful constructor, no outstanding references.
        let _ = catch_unwind(AssertUnwindSafe(|| drop(unsafe { Box::from_raw(ptr) })));
    }
}

#[no_mangle]
unsafe extern "C" fn vayun_speech_rms(data: *const u8, size: usize) -> f64 {
    attempt(|| {
        // SAFETY: only read for this call. The byte pointer may be unaligned.
        let pcm = unsafe { bytes(data, size) }?;
        if pcm.is_empty() || !pcm.len().is_multiple_of(2) {
            return None;
        }
        let sum = pcm
            .as_chunks::<2>()
            .0
            .iter()
            .map(|b| i64::from(i16::from_le_bytes([b[0], b[1]])).pow(2))
            .sum::<i64>();
        Some((sum as f64 / (size / 2) as f64).sqrt())
    })
    .unwrap_or(-1.0)
}

#[no_mangle]
unsafe extern "C" fn vayun_recognizer_new(
    dll: *const u8,
    dll_size: usize,
    folder: *const u8,
    folder_size: usize,
) -> *mut Recognizer {
    attempt(|| {
        // SAFETY: borrowed UTF-8 inputs for the duration of the call.
        let (dll, folder) = unsafe { (path(dll, dll_size)?, path(folder, folder_size)?) };
        let model = Spotter::new(dll, folder)?;
        Some(Box::into_raw(Box::new(Recognizer {
            model,
            samples: vec![],
            failed: false,
        })))
    })
    .unwrap_or(null_mut())
}

#[no_mangle]
unsafe extern "C" fn vayun_recognizer_step(
    ptr: *mut Recognizer,
    op: u32,
    data: *const u8,
    size: usize,
    out: *mut Text,
) -> u32 {
    attempt(|| {
        if out.is_null() || !size.is_multiple_of(2) || (op != 1 && size != 0) {
            return None;
        }
        // SAFETY: matching live unique handle with independent byte string.
        let (state, pcm) = unsafe { (ptr.as_mut()?, bytes(data, size)?) };
        if state.failed {
            return None;
        }
        state.failed = true;
        let text = match op {
            0 => {
                state.model.begin()?;
                ""
            }
            1 => {
                state.samples.clear();
                state.samples.extend(
                    pcm.as_chunks::<2>()
                        .0
                        .iter()
                        .map(|p| i16::from_le_bytes([p[0], p[1]])),
                );
                let result = state.model.accept(&state.samples);
                state.samples.fill(0);
                result?
            }
            2 => state.model.finish()?,
            _ => return None,
        };
        if text.len() > MAX_BYTES {
            return None;
        }
        // SAFETY: the caller copies text before its next call on this handle.
        unsafe {
            out.write(Text {
                data: text.as_ptr(),
                size: text.len(),
            })
        };
        state.failed = false;
        Some(1)
    })
    .unwrap_or(0)
}

#[no_mangle]
unsafe extern "C" fn vayun_recognizer_free(ptr: *mut Recognizer) {
    if !ptr.is_null() {
        // SAFETY: ownership returned once from the matching constructor.
        let _ = catch_unwind(AssertUnwindSafe(|| drop(unsafe { Box::from_raw(ptr) })));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn invalid_inputs_cannot_create_an_unintended_detector_or_read_pcm() {
        // SAFETY: null pointers are checked before access. No model or DLL is loaded.
        unsafe {
            assert!(vayun_listener_new(5, null(), 0, null(), 0).is_null());
            assert!(vayun_listener_new(2, null(), 0, null(), 0).is_null());
            assert!(vayun_recognizer_new(null(), 0, null(), 0).is_null());
            assert_eq!(vayun_speech_check(null(), 0), 0);
            assert_eq!(vayun_speech_rms(null(), MAX_BYTES + 1), -1.0);
            assert_eq!(vayun_speech_rms(null(), 2), -1.0);
            assert_eq!(vayun_speech_rms([0, 128].as_ptr(), 2), 32768.0);
            vayun_listener_free(null_mut());
            vayun_recognizer_free(null_mut());
        }
    }
}
