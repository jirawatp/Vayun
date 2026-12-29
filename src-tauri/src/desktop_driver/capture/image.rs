//! From raw pixels to the picture the client accepts.
use super::unavailable;
use crate::{
    desktop_driver::{
        request::Request,
        wire::{Failure, Result},
    },
    resample::Pixel,
};
use base64::{engine::general_purpose::STANDARD, Engine};
use vayun_vision::scale::{Order, Scaler};

const MEMORY: Failure = unavailable("There is not enough memory for a picture of this window.");
/// The client refuses a longer one.
const LONGEST: usize = 10 * 1024 * 1024;
/// Rows between two looks at a stop.
const BLOCK: usize = 64;

const PARTIAL: Failure = unavailable("The picture is not complete.");

fn scaler(native: [u32; 2], size: [u32; 2], order: Order) -> Result<Scaler> {
    let whole = |sides: [u32; 2]| sides.map(|side| side as usize);
    Scaler::new(whole(native), whole(size), order).ok_or(MEMORY)
}

/// Takes `native` rows of premultiplied BGRA and gives a picture of `size`.
/// Dropping the alpha of such a pixel is the same as showing it on black. The
/// client needs opaque pixels, and the corners of a window are often
/// transparent. A refusal instead of an abort when there is no memory.
pub(super) fn shrink<'a>(
    rows: impl Iterator<Item = &'a [u8]>,
    native: [u32; 2],
    size: [u32; 2],
    request: &Request,
) -> Result<Vec<Pixel>> {
    let mut scaler = scaler(native, size, Order::Bgra)?;
    for (index, row) in rows.enumerate() {
        if index % BLOCK == 0 {
            request.check()?;
        }
        scaler.push(row);
    }
    scaler.finish().ok_or(PARTIAL)
}

/// `rgb` has the `size` of the picture already, or is `native`, which is never
/// smaller. Equal pixels always give equal text: before a click the client
/// compares pictures by their hash.
pub(super) fn encode(rgb: Vec<Pixel>, native: [u32; 2], size: [u32; 2]) -> Result<String> {
    let count = |[width, height]: [u32; 2]| width as usize * height as usize;
    if rgb.is_empty() || ![count(native), count(size)].contains(&rgb.len()) {
        return Err(PARTIAL);
    }
    let small = if rgb.len() == count(size) {
        rgb
    } else {
        let mut scaler = scaler(native, size, Order::Rgb)?;
        rgb.chunks(native[0] as usize)
            .for_each(|row| scaler.push(row.as_flattened()));
        scaler.finish().ok_or(PARTIAL)?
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
    use crate::desktop_driver::{request::fake::Manual, wire::Code};
    use std::time::Duration;

    fn decode(text: &str) -> (Vec<u8>, png::Info<'static>) {
        let bytes = STANDARD.decode(text).unwrap();
        let mut reader = png::Decoder::new(std::io::Cursor::new(bytes)).read_info().unwrap();
        let mut pixels = vec![0; reader.output_buffer_size().unwrap()];
        reader.next_frame(&mut pixels).unwrap();
        (pixels, reader.info().clone())
    }

    #[test]
    fn blue_green_red_becomes_an_opaque_red_green_blue_picture() {
        // The second pixel is fully transparent, as in a rounded corner.
        let row = [1, 2, 3, 255, 0, 0, 0, 0];
        let request = Manual::new().request(Duration::from_secs(1)).0;
        let rgb = shrink([&row[..]].into_iter(), [2, 1], [2, 1], &request).unwrap();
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

    fn bgra(rgb: &[Pixel]) -> Vec<u8> {
        rgb.iter().flat_map(|[r, g, b]| [*b, *g, *r, 255]).collect()
    }

    #[test]
    fn rows_made_smaller_on_the_way_give_the_same_text_as_the_whole_picture() {
        let request = Manual::new().request(Duration::from_secs(1)).0;
        for (native, size) in [([90, 40], [90, 40]), ([91, 141], [59, 91]), ([33, 150], [32, 40])] {
            let rgb = pattern(native);
            let bytes = bgra(&rgb);
            let rows = bytes.chunks(native[0] as usize * 4);
            let small = shrink(rows, native, size, &request).unwrap();
            assert_eq!(small.len() as u32, size[0] * size[1]);
            assert_eq!(encode(small, native, size).unwrap(), encode(rgb, native, size).unwrap());
        }
    }

    #[test]
    fn a_stop_ends_the_work_between_two_blocks_of_rows() {
        let (request, cancel) = Manual::new().request(Duration::from_secs(1));
        let native = [8, 1000];
        let bytes = bgra(&pattern(native));
        let mut read = 0;
        let rows = bytes.chunks(8 * 4).inspect(|_| {
            read += 1;
            if read == 100 {
                cancel.set();
            }
        });
        let failure = shrink(rows, native, [4, 500], &request).unwrap_err();
        assert_eq!(failure.code, Code::Cancelled);
        assert!((100..=100 + BLOCK).contains(&read), "{read}");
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
        // Nor one between the two sizes.
        assert!(encode(pattern([9, 9]), [10, 10], [5, 5]).is_err());
        let request = Manual::new().request(Duration::from_secs(1)).0;
        let row = [0; 40];
        let rows = std::iter::repeat_n(&row[..], 9);
        assert_eq!(shrink(rows, [10, 10], [5, 5], &request), Err(PARTIAL));
    }
}
