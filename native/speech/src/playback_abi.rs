//! In-process Windows adapter for playout, speech levels and interruption.
//! Only the session that owns the state may call these functions. The
//! Python adapter holds the GIL throughout each synchronous call.
use crate::overlap::{self, Overlap};
use std::panic::{catch_unwind, AssertUnwindSafe};

const AUDIO: usize = 1 << 20;
const TEXT: usize = 1 << 16;

fn checked(f: impl FnOnce() -> Option<bool>) -> i32 {
    catch_unwind(AssertUnwindSafe(f))
        .ok()
        .flatten()
        .map(i32::from)
        .unwrap_or(-1)
}

fn duration(t: f64) -> bool {
    t.is_finite() && t >= 0.
}

// SAFETY: each input pointer must be readable for size bytes throughout
// one call. Output and state pointers must be valid, exclusive and disjoint.
unsafe fn audio<'a>(data: *const u8, size: usize) -> Option<&'a [u8]> {
    if size > AUDIO || !size.is_multiple_of(2) || data.is_null() {
        return None;
    }
    // SAFETY: bounded caller-owned PCM, no alignment assumed.
    Some(unsafe { std::slice::from_raw_parts(data, size) })
}

unsafe fn text<'a>(data: *const u8, size: usize) -> Option<&'a str> {
    if size > TEXT || data.is_null() {
        return None;
    }
    // SAFETY: the length excludes any trailing terminator.
    let bytes = unsafe { std::slice::from_raw_parts(data, size) };
    if bytes.contains(&0) {
        return None;
    }
    std::str::from_utf8(bytes).ok()
}

unsafe fn state<'a>(ptr: *mut Overlap) -> Option<&'a mut Overlap> {
    // SAFETY: the session supplies its own aligned state object.
    let o = unsafe { ptr.as_mut() }?;
    (o.until.is_finite()
        && o.awaiting_until.is_finite()
        && o.reply >= -1
        && [
            o.checking,
            o.pending_words,
            o.faint,
            o.protecting,
            o.cut_first,
        ]
        .iter()
        .all(|&f| f <= 1))
    .then_some(o)
}

#[no_mangle]
extern "C" fn vayun_playback_abi() -> u32 {
    1
}

#[no_mangle]
unsafe extern "C" fn vayun_playback_start(ptr: *mut Overlap, now: f64, reply: i64) -> i32 {
    checked(|| {
        if !now.is_finite() || reply < -1 {
            return None;
        }
        // SAFETY: caller holds the unique state for this call.
        unsafe { state(ptr)? }.start(now, reply);
        Some(true)
    })
}

#[no_mangle]
unsafe extern "C" fn vayun_playback_audio(
    ptr: *mut Overlap,
    data: *const u8,
    len: usize,
    now: f64,
    out: *mut u8,
    cap: usize,
) -> i32 {
    checked(|| {
        if cap != 0 && (cap != len || out.is_null()) {
            return None;
        }
        // SAFETY: PCM, state and output are three independent allocations.
        let (o, samples) = unsafe { (state(ptr)?, audio(data, len)?) };
        let output = if cap == 0 {
            &mut []
        } else {
            // SAFETY: capacity equals the checked PCM length.
            unsafe { std::slice::from_raw_parts_mut(out, cap) }
        };
        o.playback(samples, now, output)
    })
}

#[no_mangle]
unsafe extern "C" fn vayun_microphone_level(data: *const u8, len: usize, rms: *mut f64) -> i32 {
    catch_unwind(|| {
        // SAFETY: independently supplied sample buffer and scalar result.
        let (pcm, out) = unsafe { (audio(data, len)?, rms.as_mut()?) };
        let (level, heard, clear) = overlap::frame_level(pcm);
        *out = level;
        Some(i32::from(heard) + i32::from(clear))
    })
    .ok()
    .flatten()
    .unwrap_or(-1)
}

#[no_mangle]
unsafe extern "C" fn vayun_playback_faint(data: *const u8, len: usize) -> i32 {
    // SAFETY: validated caller-owned PCM.
    checked(|| Some(overlap::faint_audio(unsafe { audio(data, len)? })))
}

#[no_mangle]
unsafe extern "C" fn vayun_playback_observe(
    ptr: *mut Overlap,
    data: *const u8,
    len: usize,
    words: u32,
    seconds: f64,
) -> i32 {
    checked(|| {
        if !duration(seconds) || words > 1 {
            return None;
        }
        // SAFETY: caller supplies separate state and audio for one operation.
        let (o, pcm) = unsafe { (state(ptr)?, audio(data, len)?) };
        o.observe(pcm, words != 0, seconds);
        Some(true)
    })
}

#[no_mangle]
unsafe extern "C" fn vayun_playback_preview(
    ptr: *mut Overlap,
    data: *const u8,
    len: usize,
    words: *const u8,
    n: usize,
    seconds: f64,
    speaking: u32,
) -> i32 {
    checked(|| {
        if !duration(seconds) || speaking > 1 {
            return None;
        }
        // SAFETY: read and validate both slices before touching the state.
        let (o, pcm, value) = unsafe { (state(ptr)?, audio(data, len)?, text(words, n)?) };
        Some(o.preview(pcm, value, seconds, speaking != 0))
    })
}

#[no_mangle]
unsafe extern "C" fn vayun_playback_end(
    ptr: *mut Overlap,
    words: *const u8,
    n: usize,
    seconds: f64,
    spotting: u32,
    stopped: u32,
    deadline: f64,
) -> i32 {
    checked(|| {
        if !duration(seconds) || spotting > 1 || stopped > 1 || !deadline.is_finite() {
            return None;
        }
        // SAFETY: both inputs live for the duration of this call only.
        let (o, value) = unsafe { (state(ptr)?, text(words, n)?) };
        Some(o.end_preview(value, seconds, spotting != 0, stopped != 0, deadline))
    })
}

#[no_mangle]
unsafe extern "C" fn vayun_voice_ack(
    words: *const u8,
    n: usize,
    seconds: f64,
    finished: u32,
) -> i32 {
    checked(|| {
        if !duration(seconds) || finished > 1 {
            return None;
        }
        // SAFETY: a bounded normalized utterance.
        Some(overlap::possible_ack(
            unsafe { text(words, n)? },
            seconds,
            finished != 0,
        ))
    })
}

#[no_mangle]
unsafe extern "C" fn vayun_voice_keep_local(
    words: *const u8,
    n: usize,
    holding: u32,
    seconds: f64,
) -> i32 {
    checked(|| {
        if !duration(seconds) || holding > 1 {
            return None;
        }
        // SAFETY: a bounded unmodified transcript.
        Some(overlap::keep_local(
            unsafe { text(words, n)? },
            holding != 0,
            seconds,
        ))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::mem::{offset_of, size_of};
    #[test]
    fn state_layout_and_invalid_inputs() {
        assert_eq!(size_of::<Overlap>(), 32);
        assert_eq!(offset_of!(Overlap, until), 0);
        assert_eq!(offset_of!(Overlap, awaiting_until), 8);
        assert_eq!(offset_of!(Overlap, reply), 16);
        assert_eq!(offset_of!(Overlap, checking), 24);
        assert_eq!(offset_of!(Overlap, cut_first), 28);
        let mut state = Overlap {
            checking: 1,
            until: 4.,
            ..Overlap::default()
        };
        let original = state;
        let raw = [0u8, 44];
        // SAFETY: invalid lengths and flags are rejected before use.
        unsafe {
            assert_eq!(
                vayun_playback_audio(&mut state, raw.as_ptr(), 2, 3., std::ptr::null_mut(), 0),
                -1
            );
            assert_eq!(vayun_playback_start(&mut state, f64::NAN, 1), -1);
            assert_eq!(vayun_playback_faint(raw.as_ptr(), 1), -1);
            assert_eq!(vayun_playback_faint(raw.as_ptr(), AUDIO + 2), -1);
            assert_eq!(vayun_voice_ack(raw.as_ptr(), 2, 0.02, 0), -1);
            assert_eq!(vayun_voice_keep_local(b"".as_ptr(), 0, 0, f64::NAN), -1);
            assert_eq!(
                vayun_playback_end(&mut state, b"".as_ptr(), 0, 0.2, 2, 0, 4.),
                -1
            );
        }
        assert_eq!(state, original);
    }
}
