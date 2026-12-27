//! Call-scoped grid, OCR and identity checks. Numeric codes are private
//! to the bundled adapter and never become agent commands.
use super::{run, Image, Rect, Reply};
use crate::{
    control::{self, Kept, View, Why},
    grid::{self, Grid, Stop},
    labels::{self, Label},
    Line,
};
use std::{slice, str};

const MAX_LABELS: usize = 8192;
const MAX_BYTES: usize = 4 * 1024 * 1024;

#[repr(C)]
#[derive(Clone, Copy)]
pub struct Buffer {
    data: *const u8,
    len: usize,
}
impl Buffer {
    /// Buffer was checked by the external caller for the lifetime of this borrow.
    unsafe fn read(&self) -> Option<&[u8]> {
        if self.len == 0 {
            return Some(&[]);
        }
        if self.data.is_null() || self.len > MAX_BYTES {
            return None;
        }
        Some(unsafe { slice::from_raw_parts(self.data, self.len) })
    }
}

#[repr(C)]
pub struct Map {
    bytes: Buffer,
    width: u32,
    height: u32,
}
impl Map {
    unsafe fn unpack(&self) -> Option<Grid> {
        let (columns, rows) = (self.width as usize, self.height as usize);
        if !(1..=1024).contains(&columns)
            || !(1..=1024).contains(&rows)
            || self.bytes.len != columns * rows
        {
            return None;
        }
        Some(Grid {
            columns,
            rows,
            means: unsafe { self.bytes.read()? }.to_vec(),
        })
    }
}

/// # Safety
/// image references immutable packed RGB. dest points to capacity writable
/// bytes, out to one writable Reply. No overlap or retained memory.
#[no_mangle]
pub unsafe extern "C" fn vayun_grid(
    image: Image,
    w: u32,
    h: u32,
    dest: *mut u8,
    capacity: usize,
    out: *mut Reply,
) -> i32 {
    run(out, |r| {
        let img = unsafe { image.view()? };
        if w as usize > img.width || h as usize > img.height {
            return None;
        }
        let data = grid::grid(img, [w as usize, h as usize])?;
        if dest.is_null() || data.means.len() > capacity {
            return None;
        }
        unsafe { std::ptr::copy_nonoverlapping(data.means.as_ptr(), dest, data.means.len()) };
        r.count = data.means.len() as u32;
        r.rect = [0, 0, data.columns as i32, data.rows as i32];
        Some(1)
    })
}

/// # Safety
/// Each map holds its declared number of readable bytes. area is four
/// signed coordinates and out is separate writable storage for one reply.
#[no_mangle]
pub unsafe extern "C" fn vayun_patch(
    op: u32,
    a: Map,
    b: Map,
    area: *const Rect,
    out: *mut Reply,
) -> i32 {
    run(out, |r| {
        let (a, b) = unsafe { (a.unpack()?, b.unpack()?) };
        let rect = unsafe { *area.as_ref()? };
        let reason = match op {
            0 => {
                if let Some(count) = grid::differing(&a, &b) {
                    r.count = count as u32;
                    return Some(0);
                }
                return Some(1);
            }
            1 => grid::outside(&a, &b, rect),
            2 => grid::over(&a, &b, rect),
            _ => return None,
        };
        Some(match reason {
            None => 0,
            Some(Stop::Size) => 1,
            Some(Stop::Outside(m, n)) => {
                r.rect = [0, 0, m as i32, n as i32];
                2
            }
            Some(Stop::Span) => 3,
            Some(Stop::Cover(m, n)) => {
                r.rect = [0, 0, m as i32, n as i32];
                4
            }
        })
    })
}

// Each record uses four i32 coordinates, two u32 lengths and a byte
// of Unicode properties, followed by the normalized and masked UTF-8.
fn rows(mut bytes: &[u8]) -> Option<Vec<Label<'_>>> {
    fn number(chunk: &[u8]) -> u32 {
        u32::from_le_bytes(chunk.try_into().unwrap())
    }
    let mut result = Vec::new();
    while !bytes.is_empty() {
        let prefix = bytes.get(..25)?;
        let rect = std::array::from_fn(|i| number(&prefix[4 * i..4 * i + 4]) as i32);
        let size = number(&prefix[16..20]) as usize;
        let kind_size = number(&prefix[20..24]) as usize;
        let flags = prefix[24];
        if result.len() >= MAX_LABELS || flags > 3 || size > 65536 || kind_size > 65536 {
            return None;
        }
        let tail = &bytes[25..];
        let text = str::from_utf8(tail.get(..size)?).ok()?;
        let kind = str::from_utf8(tail.get(size..size + kind_size)?).ok()?;
        result.push(Label {
            line: Line { text, kind, rect },
            has_alnum: flags & 1 != 0,
            has_digit: flags & 2 != 0,
        });
        bytes = &tail[size + kind_size..];
    }
    Some(result)
}

/// # Safety
/// rects holds count immutable Rect values. mask holds count writable
/// bytes, separate from area (one Rect). Output is only valid on success.
#[no_mangle]
pub unsafe extern "C" fn vayun_placed(
    rects: *const Rect,
    count: usize,
    area: *const Rect,
    mask: *mut u8,
) -> i32 {
    if count > MAX_LABELS || rects.is_null() || area.is_null() || mask.is_null() {
        return -1;
    }
    let boxes = unsafe { slice::from_raw_parts(rects, count) };
    let area = unsafe { *area };
    for (i, &rect) in boxes.iter().enumerate() {
        unsafe { mask.add(i).write(u8::from(labels::inside(rect, area))) };
    }
    0
}

/// # Safety
/// Both buffers refer to immutable memory for the call. out points
/// to a distinct writable Reply. The reply carries an index, never OCR.
#[no_mangle]
pub unsafe extern "C" fn vayun_new_text(a: Buffer, b: Buffer, out: *mut Reply) -> i32 {
    run(out, |r| {
        let (a, b) = unsafe { (rows(a.read()?)?, rows(b.read()?)?) };
        if let Some(i) = labels::new_text(&a, &b) {
            r.count = i as u32;
            return Some(1);
        }
        Some(0)
    })
}

/// # Safety
/// out points to one writable reply.
#[no_mangle]
pub unsafe extern "C" fn vayun_corner(
    w: i32,
    h: i32,
    scale: f64,
    system: u32,
    out: *mut Reply,
) -> i32 {
    run(out, |r| {
        if !scale.is_finite() || scale <= 0.0 || w <= 0 || h <= 0 {
            return None;
        }
        let platform = match system {
            1 => "win32",
            2 => "darwin",
            3 => "linux",
            _ => return Some(0),
        };
        r.rect = control::buttons_corner([w, h], scale, platform)?;
        Some(1)
    })
}

/// # Safety
/// Both pointers refer to a readable Rect.
#[no_mangle]
pub unsafe extern "C" fn vayun_touches(a: *const Rect, b: *const Rect) -> i32 {
    if a.is_null() || b.is_null() {
        return -1;
    }
    i32::from(unsafe { control::touches(*a, Some(*b)) })
}

#[repr(C)]
pub struct Screen {
    size: [i32; 2],
    content: [i32; 2],
    scale: f64,
    lines: Buffer,
}
#[repr(C)]
pub struct Target {
    size: [i32; 2],
    rect: Rect,
    text: Buffer,
    lines: Buffer,
}

/// # Safety
/// now and optionally prior reference immutable observations with live
/// readable buffers throughout this call. out is separate writable storage.
#[no_mangle]
pub unsafe extern "C" fn vayun_identity(
    now: *const Screen,
    prior: *const Target,
    x: f64,
    y: f64,
    out: *mut Reply,
) -> i32 {
    run(out, |r| {
        let now = unsafe { now.as_ref()? };
        if !now.scale.is_finite()
            || now.scale <= 0.0
            || !x.is_finite()
            || !y.is_finite()
            || now
                .content
                .into_iter()
                .zip(now.size)
                .any(|(seen, full)| seen < 1 || seen > full)
        {
            return None;
        }
        let read = |bytes| {
            Some(
                rows(bytes)?
                    .into_iter()
                    .map(|label| label.line)
                    .collect::<Vec<_>>(),
            )
        };
        let current = read(unsafe { now.lines.read()? })?;
        let Some(prior) = (unsafe { prior.as_ref() }) else {
            let (rect, i) = control::at(now.content, now.scale, &current, x, y);
            r.rect = rect;
            r.count = i.map_or(0, |index| (index + 1) as u32);
            return Some(0);
        };
        let saved = read(unsafe { prior.lines.read()? })?;
        let kept = Kept {
            size: prior.size,
            rect: prior.rect,
            text: str::from_utf8(unsafe { prior.text.read()? }).ok()?,
            lines: &saved,
        };
        let view = View {
            size: now.size,
            content: now.content,
            scale: now.scale,
            lines: &current,
        };
        let check = control::differs(kept, view, x, y);
        r.count = check.line.map_or(0, |i| (i + 1) as u32);
        r.score = check.overlap.unwrap_or(-1.0);
        r.tone = check.window_share.unwrap_or(-1.0);
        Some(match check.reason {
            None => 0,
            Some(Why::Size) => 1,
            Some(Why::Off) => 2,
            Some(Why::Position) => 3,
            Some(Why::Text) => 4,
            Some(Why::Row) => 5,
            Some(Why::Window) => 6,
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn malformed_label_batches_never_become_empty_context() {
        assert!(rows(&[]).unwrap().is_empty());
        for n in 1..25 {
            assert!(rows(&vec![0; n]).is_none());
        }
        let mut record = vec![0; 25];
        record[16] = 1;
        assert!(rows(&record).is_none());
        record.push(0xff);
        assert!(rows(&record).is_none());
        record[25] = b'x';
        assert_eq!(rows(&record).unwrap()[0].line.text, "x");
        record[24] = 4;
        assert!(rows(&record).is_none());
    }
}
