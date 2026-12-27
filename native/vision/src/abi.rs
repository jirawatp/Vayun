//! Small in-process ABI for the transitional Windows worker. All buffers
//! belong to the caller and are valid for a single synchronous call.
//! Negative status is always a hard failure, never evidence of a match.
use super::{
    appearance,
    block::{self, Block, Why},
    difference, Rect, Rgb, MAX_PIXELS,
};
use std::{panic::catch_unwind, slice};

mod guards;

#[repr(C)]
pub struct Image {
    data: *const u8,
    len: usize,
    width: u32,
    height: u32,
}

impl Image {
    // SAFETY: valid, immutable caller buffer of len bytes throughout the call.
    unsafe fn view(&self) -> Option<Rgb<'_>> {
        if self.data.is_null() || self.len > MAX_PIXELS * 3 {
            return None;
        }
        Rgb::new(self.width as usize, self.height as usize, unsafe {
            slice::from_raw_parts(self.data, self.len)
        })
    }
}

// Fixed layout on both sides. Operation-specific meanings are assigned in
// the entry points. No pointers, strings or allocation cross in the reply.
#[repr(C)]
#[derive(Default, Clone, Copy)]
pub struct Reply {
    rect: Rect,
    rgb: [u8; 3],
    count: u32,
    score: f64,
    tone: f64,
}

#[no_mangle]
pub extern "C" fn vayun_vision_abi() -> u32 {
    2
}

fn run(out: *mut Reply, f: impl FnOnce(&mut Reply) -> Option<i32> + std::panic::UnwindSafe) -> i32 {
    if out.is_null() {
        return -1;
    }
    catch_unwind(|| {
        let mut result = Reply::default();
        let status = f(&mut result)?;
        // All callers require exclusive writable storage for one Reply.
        unsafe { out.write(result) };
        Some(status)
    })
    .ok()
    .flatten()
    .unwrap_or(-1)
}

/// # Safety
/// Each image refers to a readable RGB buffer, out is a separate writable Reply.
#[no_mangle]
pub unsafe extern "C" fn vayun_diff(
    before: Image,
    after: Image,
    threshold: u32,
    min_pixels: u32,
    min_side: u32,
    out: *mut Reply,
) -> i32 {
    run(out, |r| {
        let change = difference(
            unsafe { before.view()? },
            unsafe { after.view()? },
            threshold.try_into().ok()?,
            min_pixels as usize,
            min_side as usize,
        )?;
        r.rect = change.bounds.unwrap_or_default();
        r.count = change.pixels as u32;
        Some(i32::from(change.changed))
    })
}

/// # Safety
/// image refers to a readable RGB buffer. rect points to four i32s.
/// dest is a separate writable byte buffer of capacity bytes. out is a
/// separate writable Reply. No output buffer is retained after the call.
#[no_mangle]
pub unsafe extern "C" fn vayun_look(
    image: Image,
    rect: *const Rect,
    limit_w: u32,
    limit_h: u32,
    dest: *mut u8,
    capacity: usize,
    out: *mut Reply,
) -> i32 {
    run(out, |r| {
        let img = unsafe { image.view()? };
        let rect = unsafe { *rect.as_ref()? };
        if rect.iter().any(|&v| !(-65536..=65536).contains(&v))
            || limit_w as usize > img.width
            || limit_h as usize > img.height
            || limit_w == 0
            || limit_h == 0
        {
            return None;
        }
        let Some(look) = appearance::look(img, rect, [limit_w as usize, limit_h as usize]) else {
            return Some(0);
        };
        let n = look.edges.len();
        if dest.is_null() || capacity < n + 48 {
            return None;
        }
        unsafe {
            std::ptr::copy_nonoverlapping(look.edges.as_ptr(), dest, n);
            std::ptr::copy_nonoverlapping(look.tone.as_ptr(), dest.add(n), 48);
        }
        r.rect = look.rect;
        r.count = (n + 48) as u32;
        Some(1)
    })
}

/// # Safety
/// rect points to four i32s and saved holds len immutable bytes produced
/// by vayun_look. Image and output buffers follow vayun_diff's contract.
#[no_mangle]
pub unsafe extern "C" fn vayun_compare_look(
    image: Image,
    rect: *const Rect,
    saved: *const u8,
    len: usize,
    out: *mut Reply,
) -> i32 {
    run(out, |r| {
        let img = unsafe { image.view()? };
        let rect = unsafe { *rect.as_ref()? };
        let [l, t, right, b] = rect;
        if saved.is_null()
            || !(1..32768).contains(&l)
            || !(1..32768).contains(&t)
            || !(l + 4..=32768).contains(&right)
            || !(t + 4..=32768).contains(&b)
        {
            return None;
        }
        let n = ((right - l) * (b - t)) as usize;
        if n > MAX_PIXELS || len != n + 48 {
            return None;
        }
        let bytes = unsafe { slice::from_raw_parts(saved, len) };
        let kept = appearance::Look {
            rect,
            edges: bytes[..n].to_vec(),
            tone: bytes[n..].try_into().ok()?,
        };
        let Some((same, shape, tone)) = appearance::compare(&kept, img) else {
            return Some(0);
        };
        r.score = shape;
        r.tone = tone;
        Some(if same { 2 } else { 1 })
    })
}

fn describe(r: &mut Reply, result: Result<Block, Why>) -> i32 {
    match result {
        Ok(block) => {
            r.rect = block.rect;
            r.rgb = block.colour;
            r.score = block.spread;
            1
        }
        Err(Why::OutsideArea) => 2,
        Err(Why::TooLarge) => 3,
        Err(Why::TooSmall) => 4,
        Err(Why::PastEdge) => 5,
        Err(Why::OtherColour(rgb)) => {
            r.rgb = rgb;
            6
        }
        Err(Why::OtherSize([width, height])) => {
            r.rect = [0, 0, width, height];
            7
        }
        Err(Why::Uneven) => 8,
        Err(Why::TextOnBlock(i)) => {
            r.count = i as u32;
            9
        }
    }
}

/// # Safety
/// area is four i32s. lines contains line_count contiguous arrays of four
/// i32s. kept is a prior block result when required. All are read-only and
/// live for the entire call. Image and out follow vayun_diff's contract.
#[no_mangle]
pub unsafe extern "C" fn vayun_block(
    op: u32,
    image: Image,
    x: i32,
    y: i32,
    area: *const Rect,
    kept: *const Reply,
    lines: *const Rect,
    line_count: usize,
    out: *mut Reply,
) -> i32 {
    run(out, |r| {
        let img = unsafe { image.view()? };
        let area = unsafe { *area.as_ref()? };
        if !img.contains(area) || line_count > 65536 {
            return None;
        }
        let lines = if line_count == 0 {
            &[][..]
        } else {
            if lines.is_null() {
                return None;
            }
            unsafe { slice::from_raw_parts(lines, line_count) }
        };
        if op <= 2 && (!(0..img.width as i32).contains(&x) || !(0..img.height as i32).contains(&y))
        {
            return Some(2);
        }
        if op == 0 {
            return Some(describe(r, block::grow(img, x, y, area)));
        }
        if op == 1 {
            return Some(describe(r, block::agreed(img, x, y, area, lines)));
        }
        let data = unsafe { kept.as_ref()? };
        if !img.contains(data.rect) || !data.score.is_finite() {
            return None;
        }
        let kept = Block {
            rect: data.rect,
            colour: data.rgb,
            spread: data.score,
        };
        match op {
            2 => Some(describe(r, block::matches(img, x, y, area, kept, lines))),
            3 => Some(i32::from(block::changed(img, kept))),
            4 | 5 => {
                let hit = if op == 4 {
                    block::find(img, area, kept, lines)
                } else {
                    block::only(img, area, kept, lines)
                };
                Some(hit.map_or(0, |block| describe(r, Ok(block))))
            }
            _ => None,
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ptr::{null, null_mut};

    fn black() -> Image {
        static DATA: [u8; 12 * 12 * 3] = [0; 12 * 12 * 3];
        Image {
            data: DATA.as_ptr(),
            len: DATA.len(),
            width: 12,
            height: 12,
        }
    }

    #[test]
    fn rejected_calls_never_write_a_partial_result() {
        let mut reply = Reply {
            count: 7,
            ..Reply::default()
        };
        let mut too_short = black();
        too_short.len -= 1;
        let mut saved = [42u8; 147];
        let rect = [3, 3, 8, 8];
        // All non-null buffers live through the calls. The supplied
        // capacity is one less than the required 10*10+48 bytes.
        unsafe {
            assert_eq!(vayun_diff(too_short, black(), 10, 16, 4, &mut reply), -1);
            assert_eq!(vayun_diff(black(), black(), 10, 16, 4, null_mut()), -1);
            assert_eq!(
                vayun_look(
                    black(),
                    &rect,
                    12,
                    12,
                    saved.as_mut_ptr(),
                    saved.len(),
                    &mut reply
                ),
                -1
            );
            assert_eq!(
                vayun_compare_look(
                    black(),
                    &[1, 1, 11, 11],
                    saved.as_ptr(),
                    saved.len(),
                    &mut reply
                ),
                -1
            );
            assert_eq!(
                vayun_block(1, black(), 4, 4, &rect, null(), null(), 1, &mut reply),
                -1
            );
            assert_eq!(
                vayun_block(2, black(), 4, 4, &rect, null(), null(), 0, &mut reply),
                -1
            );
        }
        assert_eq!(reply.count, 7);
        assert_eq!(saved, [42; 147]);
    }

    #[test]
    fn caller_keeps_the_reference_and_only_its_exact_length_can_match() {
        let mut saved = [91u8; 150];
        let mut reply = Reply::default();
        let mut result = Reply::default();
        assert_eq!(vayun_vision_abi(), 2);
        unsafe {
            assert_eq!(
                vayun_look(
                    black(),
                    &[3, 3, 8, 8],
                    12,
                    12,
                    saved.as_mut_ptr(),
                    saved.len(),
                    &mut reply
                ),
                1
            );
            assert_eq!(reply.count, 148);
            assert_eq!(reply.rect, [1, 1, 11, 11]);
            assert_eq!(&saved[148..], &[91, 91]);
            assert_eq!(
                vayun_compare_look(black(), &reply.rect, saved.as_ptr(), 148, &mut result),
                2
            );
            assert_eq!(
                vayun_compare_look(black(), &reply.rect, saved.as_ptr(), 150, &mut result),
                -1
            );
        }
    }
}
