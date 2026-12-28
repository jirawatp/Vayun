//! Compare the two approved OCR frames at the actual input point. The
//! dispatch guard rechecks the first frame byte-for-byte before input.
//! Keep only the clipped RGB patch, never a second window-sized bitmap.
use ring::digest::{digest, SHA256};
use std::io::Cursor;
use vayun_vision::{difference, Rgb};

const RADIUS: usize = 12;
const MAX_EDGE: usize = 1280;
const MAX_BYTES: usize = 8 * 1024 * 1024;
const CANNOT_START: &str = "The target region could not be read. The proposed input was not run.";
const UNKNOWN: &str = "The input may have run. The target region could not be compared. Read again before continuing.";
pub(super) const UNCHANGED: &str =
    "The input may have run. The target region did not visibly change. Read again before continuing.";

// No Debug, serialization or raw image accessor outside this module.
pub(super) struct Sample {
    size: [usize; 2],
    rect: [usize; 4],
    rgb: Vec<u8>,
}

impl Sample {
    fn at([w, h]: [usize; 2], [x, y]: [i32; 2]) -> Option<Self> {
        let (x, y) = (usize::try_from(x).ok()?, usize::try_from(y).ok()?);
        if x >= w || y >= h {
            return None;
        }
        let rect = [
            x.saturating_sub(RADIUS),
            y.saturating_sub(RADIUS),
            (x + RADIUS + 1).min(w),
            (y + RADIUS + 1).min(h),
        ];
        Some(Self::empty([w, h], rect))
    }

    fn empty(size: [usize; 2], rect: [usize; 4]) -> Self {
        let [left, top, right, bottom] = rect;
        Self {
            size,
            rect,
            rgb: Vec::with_capacity(3 * (right - left) * (bottom - top)),
        }
    }

    fn row(&mut self, y: usize, bytes: &[u8], channels: usize) {
        let [left, top, right, bottom] = self.rect;
        if (top..bottom).contains(&y) {
            for p in bytes[left * channels..right * channels].chunks_exact(channels) {
                if channels >= 3 {
                    self.rgb.extend_from_slice(&p[..3]);
                } else {
                    self.rgb.extend_from_slice(&[p[0]; 3]);
                }
            }
        }
    }

    fn pixels(&self) -> Option<Rgb<'_>> {
        let [left, top, right, bottom] = self.rect;
        Rgb::new(right - left, bottom - top, &self.rgb)
    }
}

/// One decode, even when the same observation ends a check and starts
/// another at a different point. No retry or polling on a missing frame.
pub(super) fn check(
    before: Option<Sample>,
    next: Option<[i32; 2]>,
    png: &[u8],
    fingerprint: [u8; 32],
) -> Result<Option<Sample>, &'static str> {
    if before.is_none() && next.is_none() {
        return Ok(None);
    }
    let failure = if before.is_some() { UNKNOWN } else { CANNOT_START };
    if !(45..=MAX_BYTES).contains(&png.len()) || digest(&SHA256, png).as_ref() != fingerprint {
        return Err(failure);
    }
    let mut decoder = png::Decoder::new(Cursor::new(png));
    decoder.set_limits(png::Limits { bytes: MAX_BYTES });
    decoder.set_ignore_text_chunk(true);
    decoder.set_ignore_iccp_chunk(true);
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    let mut reader = decoder.read_info().map_err(|_| failure)?;
    let info = reader.info();
    let size = [info.width as usize, info.height as usize];
    let (color, depth) = reader.output_color_type();
    if !size.iter().all(|n| (1..=MAX_EDGE).contains(n))
        || info.interlaced
        || info.animation_control.is_some()
        || color == png::ColorType::Indexed
        || depth != png::BitDepth::Eight
        || before.as_ref().is_some_and(|old| old.size != size)
    {
        return Err(failure);
    }
    let mut after = before.as_ref().map(|old| Sample::empty(size, old.rect));
    let mut next = next
        .map(|point| Sample::at(size, point).ok_or(CANNOT_START))
        .transpose()?;
    let channels = color.samples();
    for y in 0..size[1] {
        let row = reader.next_row().map_err(|_| failure)?.ok_or(failure)?;
        if row.data().len() != size[0] * channels {
            return Err(failure);
        }
        for sample in after.iter_mut().chain(next.iter_mut()) {
            sample.row(y, row.data(), channels);
        }
    }
    if reader.next_row().map_err(|_| failure)?.is_some() {
        return Err(failure);
    }
    reader.finish().map_err(|_| failure)?;
    if let (Some(before), Some(after)) = (before, after) {
        // Match pixel_types.py. A caret or a change beside the control
        // is insufficient. Ignore alpha exactly as in the RGB reference.
        let change = difference(
            before.pixels().ok_or(UNKNOWN)?,
            after.pixels().ok_or(UNKNOWN)?,
            10,
            16,
            4,
        )
        .ok_or(UNKNOWN)?;
        if !change.changed {
            return Err(UNCHANGED);
        }
    }
    Ok(next)
}
