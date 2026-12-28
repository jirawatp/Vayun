//! The parts of an encoded JPEG. An encoder may add when, where or with what
//! a picture was made. None of that leaves with it.

/// The same picture without comments, EXIF, XMP, colour profiles or an
/// embedded preview. None if it is not one whole picture of this size.
pub(super) fn plain(jpeg: &[u8], size: [u32; 2]) -> Option<Vec<u8>> {
    let mut rest = jpeg.strip_prefix(b"\xff\xd8")?;
    let mut out = Vec::with_capacity(jpeg.len());
    out.extend_from_slice(b"\xff\xd8");
    let [mut sized, mut drawn] = [false; 2];
    // The end has to be the end, with no second picture behind it.
    while rest != b"\xff\xd9" {
        let [0xff, kind, high, low, ..] = *rest else {
            return None;
        };
        let length = usize::from(u16::from_be_bytes([high, low]));
        let part = rest.get(..length + 2).filter(|_| length >= 2)?;
        match kind {
            // The header, without its optional preview.
            0xe0 if length == 16 && part[4..].starts_with(b"JFIF\0") => out.extend_from_slice(part),
            0xe0..=0xef | 0xfe => {}
            0xc0..=0xc2 => {
                let [_, h1, h0, w1, w0, ..] = *part.get(4..)? else {
                    return None;
                };
                let found = [[w1, w0], [h1, h0]].map(|side| u32::from(u16::from_be_bytes(side)));
                if sized || found != size {
                    return None;
                }
                sized = true;
                out.extend_from_slice(part);
            }
            // Tables and the restart interval.
            0xdb | 0xc4 | 0xdd => out.extend_from_slice(part),
            0xda if sized => {
                let pixels = &rest[part.len()..];
                let end = pixels.windows(2).position(marker)?;
                out.extend_from_slice(&rest[..part.len() + end]);
                rest = &pixels[end..];
                drawn = true;
                continue;
            }
            _ => return None,
        }
        rest = &rest[part.len()..];
    }
    out.extend_from_slice(rest);
    drawn.then_some(out)
}

// Between pixels, 0xff is followed by 0, by a restart or by more filling.
fn marker(pair: &[u8]) -> bool {
    pair[0] == 0xff && !matches!(pair[1], 0 | 0xd0..=0xd7 | 0xff)
}
