//! From raw pixels to the picture the client accepts.
use super::unavailable;
use crate::{
    desktop_driver::wire::{Failure, Result},
    resample::{Pixel, View},
};
use base64::{engine::general_purpose::STANDARD, Engine};

const MEMORY: Failure = unavailable("There is not enough memory for a picture of this window.");
/// The client refuses a longer one.
const LONGEST: usize = 10 * 1024 * 1024;

/// Appends one row of premultiplied BGRA. Dropping the alpha of such a pixel
/// is the same as showing it on black. The client needs opaque pixels, and
/// the corners of a window are often transparent.
pub(super) fn append(row: &[u8], rgb: &mut Vec<Pixel>) {
    rgb.extend(row.as_chunks::<4>().0.iter().map(|[b, g, r, _]| [*r, *g, *b]));
}

/// Room for the whole picture, or a refusal instead of an abort.
pub(super) fn room([width, height]: [u32; 2]) -> Result<Vec<Pixel>> {
    let mut rgb = Vec::new();
    rgb.try_reserve_exact(width as usize * height as usize)
        .map_err(|_| MEMORY)?;
    Ok(rgb)
}

/// Never larger than `native`. Equal pixels always give equal text: before a
/// click the client compares pictures by their hash.
pub(super) fn encode(rgb: Vec<Pixel>, native: [u32; 2], size: [u32; 2]) -> Result<String> {
    let [width, height] = native.map(|side| side as usize);
    if rgb.len() != width * height || rgb.is_empty() {
        return Err(unavailable("The picture is not complete."));
    }
    let small = if size == native {
        rgb
    } else {
        let view = View {
            pixels: &rgb,
            stride: width,
            w: width,
            h: height,
        };
        view.resize(size[0] as usize, size[1] as usize).ok_or(MEMORY)?
    };
    let mut bytes = Vec::new();
    let written = write(&mut bytes, &small, size);
    let text = STANDARD.encode(&bytes);
    if written.is_err() || text.len() > LONGEST {
        return Err(unavailable("The picture could not be packed."));
    }
    Ok(text)
}

/// No alpha, no palette, no text and no other extra part.
fn write(bytes: &mut Vec<u8>, rgb: &[Pixel], [width, height]: [u32; 2]) -> std::result::Result<(), png::EncodingError> {
    let mut encoder = png::Encoder::new(bytes, width, height);
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.set_compression(png::Compression::Balanced);
    let mut writer = encoder.write_header()?;
    writer.write_image_data(rgb.as_flattened())?;
    writer.finish()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decode(text: &str) -> (Vec<u8>, png::Info<'static>) {
        let bytes = STANDARD.decode(text).unwrap();
        let mut reader = png::Decoder::new(std::io::Cursor::new(bytes)).read_info().unwrap();
        let mut pixels = vec![0; reader.output_buffer_size().unwrap()];
        reader.next_frame(&mut pixels).unwrap();
        (pixels, reader.info().clone())
    }

    #[test]
    fn blue_green_red_becomes_an_opaque_red_green_blue_picture() {
        let mut rgb = room([2, 1]).unwrap();
        // The second pixel is fully transparent, as in a rounded corner.
        append(&[1, 2, 3, 255, 0, 0, 0, 0], &mut rgb);
        assert_eq!(rgb, [[3, 2, 1], [0, 0, 0]]);
        let (pixels, info) = decode(&encode(rgb, [2, 1], [2, 1]).unwrap());
        assert_eq!(pixels, [3, 2, 1, 0, 0, 0]);
        assert_eq!((info.width, info.height), (2, 1));
        assert_eq!(info.color_type, png::ColorType::Rgb);
        assert!(!info.interlaced);
    }

    fn pattern([width, height]: [u32; 2]) -> Vec<Pixel> {
        let pixel = |n: u32| [(n % 251) as u8, (n / 7 % 256) as u8, (n * 31 % 256) as u8];
        (0..width * height).map(pixel).collect()
    }

    #[test]
    fn equal_pixels_give_equal_text_and_one_changed_pixel_does_not() {
        for (native, size) in [([90, 40], [90, 40]), ([90, 40], [30, 13])] {
            let first = encode(pattern(native), native, size).unwrap();
            assert_eq!(first, encode(pattern(native), native, size).unwrap());
            let mut other = pattern(native);
            other[40 * 45 + 7] = [255, 255, 255];
            assert_ne!(first, encode(other, native, size).unwrap());
        }
    }

    #[test]
    fn a_smaller_picture_is_a_mean_and_not_a_sample() {
        // One black column in three: every pixel left must show some of it.
        let native = [300, 30];
        let rgb = (0..9000).map(|n| if n % 3 == 0 { [0; 3] } else { [240; 3] }).collect();
        let (pixels, _) = decode(&encode(rgb, native, [100, 10]).unwrap());
        assert_eq!(pixels.len(), 3000);
        assert!(pixels.iter().all(|value| (100..230).contains(value)));
    }

    #[test]
    fn only_the_three_needed_parts_are_written() {
        let bytes = STANDARD.decode(encode(pattern([64, 64]), [64, 64], [64, 64]).unwrap());
        let bytes = bytes.unwrap();
        let (mut at, mut names) = (8, Vec::new());
        while at < bytes.len() {
            let length = u32::from_be_bytes(bytes[at..at + 4].try_into().unwrap()) as usize;
            names.push(String::from_utf8(bytes[at + 4..at + 8].to_vec()).unwrap());
            at += length + 12;
        }
        names.dedup();
        assert_eq!(names, ["IHDR", "IDAT", "IEND"]);
    }

    #[test]
    fn a_short_or_empty_picture_is_refused() {
        let mut short = pattern([10, 10]);
        short.pop();
        assert!(encode(short, [10, 10], [10, 10]).is_err());
        assert!(encode(Vec::new(), [0, 0], [1, 1]).is_err());
    }
}
