//! The pixels of a picture as blue, green and red, checked before anything is allocated.
use super::{Alpha, Order, Refused, Result, Source, MAX_PIXELS, MAX_PNG, MAX_SIDE};
use std::io::Cursor;
use vayun_vision::picture::{bgr, bgr_on_white, Kind};

/// Tight rows of three bytes, the order that the encoder of Windows takes.
pub(super) struct Bgr {
    pub(super) data: Vec<u8>,
    pub(super) size: [u32; 2],
}

pub(super) fn read(source: Source<'_>, alpha: Alpha) -> Result<Bgr> {
    match source {
        Source::Png(file) => png(file, alpha),
        Source::Pixels {
            data,
            width,
            height,
            order,
        } => raw(data, [width, height], order, alpha),
    }
}

fn count([width, height]: [u32; 2]) -> Result<usize> {
    if width == 0 || height == 0 {
        return Err(Refused::Unreadable);
    }
    if width > MAX_SIDE || height > MAX_SIDE || width * height > MAX_PIXELS {
        return Err(Refused::TooBig);
    }
    Ok((width * height) as usize)
}

fn raw(data: &[u8], size: [u32; 2], order: Order, alpha: Alpha) -> Result<Bgr> {
    let pixels = count(size)?;
    if data.len() != pixels * 4 {
        return Err(Refused::Unreadable);
    }
    let kind = match order {
        Order::Bgra => Kind::Bgra,
        Order::Rgba => Kind::Rgba,
    };
    let mut rows = Vec::with_capacity(pixels * 3);
    add(data, kind, alpha, &mut rows);
    Ok(Bgr { data: rows, size })
}

fn add(row: &[u8], kind: Kind, alpha: Alpha, out: &mut Vec<u8>) {
    match alpha {
        Alpha::Ignore => bgr(row, kind, out),
        Alpha::OnWhite => bgr_on_white(row, kind, out),
    }
}

fn png(file: &[u8], alpha: Alpha) -> Result<Bgr> {
    if file.len() > MAX_PNG {
        return Err(Refused::TooBig);
    }
    // Reads the size from the header and refuses animation, text and EXIF.
    if !crate::decision::valid_png(file) {
        return Err(Refused::Unreadable);
    }
    decode(file, alpha).ok_or(Refused::Unreadable)
}

fn decode(file: &[u8], alpha: Alpha) -> Option<Bgr> {
    let mut decoder = png::Decoder::new(Cursor::new(file));
    decoder.set_limits(png::Limits { bytes: MAX_PNG });
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    let mut reader = decoder.read_info().ok()?;
    let info = reader.info();
    let size = [info.width, info.height];
    let pixels = count(size).ok()?;
    let (color, depth) = reader.output_color_type();
    if info.interlaced || depth != png::BitDepth::Eight {
        return None;
    }
    let kind = match color {
        png::ColorType::Grayscale => Kind::Gray,
        png::ColorType::GrayscaleAlpha => Kind::GrayAlpha,
        png::ColorType::Rgb => Kind::Rgb,
        png::ColorType::Rgba => Kind::Rgba,
        png::ColorType::Indexed => return None,
    };
    let mut data = Vec::with_capacity(pixels * 3);
    for _ in 0..size[1] {
        let row = reader.next_row().ok()??;
        let row = row.data();
        if row.len() != size[0] as usize * color.samples() {
            return None;
        }
        add(row, kind, alpha, &mut data);
    }
    // The checksum at the end of the pixels.
    reader.finish().ok()?;
    Some(Bgr { data, size })
}
