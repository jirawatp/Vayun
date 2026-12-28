//! The pixels of a picture as blue, green and red, checked before anything is allocated.
use super::{Alpha, Order, Refused, Result, Source, MAX_PIXELS, MAX_PNG, MAX_SIDE};
use std::io::Cursor;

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
    let mut bgr = Vec::with_capacity(pixels * 3);
    for &[a, green, c, opacity] in data.as_chunks::<4>().0 {
        let [blue, red] = if order == Order::Bgra { [a, c] } else { [c, a] };
        bgr.extend(on(alpha, [blue, green, red], opacity));
    }
    Ok(Bgr { data: bgr, size })
}

fn on(alpha: Alpha, color: [u8; 3], opacity: u8) -> [u8; 3] {
    if alpha == Alpha::Ignore || opacity == 255 {
        return color;
    }
    // Rounded as Pillow's paste rounds it.
    color.map(|c| {
        let sum = u32::from(c) * u32::from(opacity) + 255 * u32::from(255 - opacity);
        ((sum + 127) / 255) as u8
    })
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
    let mut data = Vec::with_capacity(pixels * 3);
    for _ in 0..size[1] {
        let row = reader.next_row().ok()??;
        let row = row.data();
        if row.len() != size[0] as usize * color.samples() {
            return None;
        }
        for pixel in row.chunks_exact(color.samples()) {
            let (color, opacity) = match *pixel {
                [gray] => ([gray; 3], 255),
                [gray, opacity] => ([gray; 3], opacity),
                [red, green, blue] => ([blue, green, red], 255),
                [red, green, blue, opacity] => ([blue, green, red], opacity),
                _ => return None,
            };
            data.extend(on(alpha, color, opacity));
        }
    }
    // The checksum at the end of the pixels.
    reader.finish().ok()?;
    Some(Bgr { data, size })
}
