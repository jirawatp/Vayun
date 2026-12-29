//! From raw pixels to the picture the client accepts.
use super::{digest::Digest, unavailable};
use crate::{
    desktop_driver::{
        request::Request,
        wire::{Failure, Result},
    },
    resample::Pixel,
};
use base64::{engine::general_purpose::STANDARD, Engine};
use std::io::Write;
use vayun_vision::{
    filter::{self, Filter},
    scale::{Order, Scaler},
};

const MEMORY: Failure = unavailable("There is not enough memory for a picture of this window.");
/// The client refuses a longer one.
const LONGEST: usize = 10 * 1024 * 1024;
/// Rows between two looks at a stop.
pub(super) const BLOCK: usize = 64;

/// Bytes of the packed picture in one part of the file.
const PART: usize = 64 * 1024;

pub(super) const PARTIAL: Failure = unavailable("The picture is not complete.");
const UNPACKED: Failure = unavailable("The picture could not be packed.");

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

/// What the client wants to have of the pixels.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Want {
    Picture,
    /// The picture, and a digest that a later one is compared with.
    Both,
    /// Nobody looks at this picture. It is only compared.
    Digest,
}

pub(super) struct Made {
    /// Base64.
    pub(super) png: Option<String>,
    pub(super) digest: Option<Digest>,
}

/// `rgb` has the `size` of the picture already, or is `native`, which is never
/// smaller. Equal pixels always give equal text: before a click the client
/// compares pictures by their hash, or by a digest of the very same pixels.
pub(super) fn make(rgb: Vec<Pixel>, native: [u32; 2], size: [u32; 2], want: Want, request: &Request) -> Result<Made> {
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
    let digest = (want != Want::Picture).then(|| Digest::of(&small, size, request));
    let png = (want != Want::Digest).then(|| text(&small, size, request));
    Ok(Made {
        png: png.transpose()?,
        digest: digest.transpose()?,
    })
}

fn text(rgb: &[Pixel], size: [u32; 2], request: &Request) -> Result<String> {
    let bytes = pack(rgb, size, request)?;
    if base64::encoded_len(bytes.len(), true).is_none_or(|length| length > LONGEST) {
        return Err(UNPACKED);
    }
    Ok(STANDARD.encode(bytes))
}

/// A PNG without alpha, palette, text or any other extra part. With a filter
/// that suits windows, level 3 packs them about as small as level 6 with the
/// usual one, in about a quarter of the time.
fn pack(rgb: &[Pixel], [width, height]: [u32; 2], request: &Request) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    let mut encoder = png::Encoder::new(&mut bytes, width, height);
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.set_deflate_compression(png::DeflateCompression::Level(3));
    let mut writer = encoder.write_header().map_err(|_| UNPACKED)?;
    let mut stream = writer.stream_writer_with_size(PART).map_err(|_| UNPACKED)?;
    let (mut above, mut work) = (&[][..], Vec::new());
    for (index, row) in rgb.chunks(width as usize).enumerate() {
        if index % BLOCK == 0 {
            request.check()?;
        }
        let row = row.as_flattened();
        stream.set_filter(match filter::choose(above, row, &mut work) {
            Filter::None => png::Filter::NoFilter,
            Filter::Sub => png::Filter::Sub,
            Filter::Up => png::Filter::Up,
            Filter::Average => png::Filter::Avg,
            Filter::Paeth => png::Filter::Paeth,
        });
        stream.write_all(row).map_err(|_| UNPACKED)?;
        above = row;
    }
    stream.finish().map_err(|_| UNPACKED)?;
    writer.finish().map_err(|_| UNPACKED)?;
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::desktop_driver::{
        request::{fake::Manual, Cancel, Clock},
        wire::Code,
    };
    use std::{
        sync::{
            atomic::{AtomicUsize, Ordering},
            Arc,
        },
        time::{Duration, Instant},
    };

    fn decode(text: &str) -> (Vec<u8>, png::Info<'static>) {
        let bytes = STANDARD.decode(text).unwrap();
        let mut reader = png::Decoder::new(std::io::Cursor::new(bytes)).read_info().unwrap();
        let mut pixels = vec![0; reader.output_buffer_size().unwrap()];
        reader.next_frame(&mut pixels).unwrap();
        (pixels, reader.info().clone())
    }

    fn request() -> Request {
        Manual::new().request(Duration::from_secs(1)).0
    }

    fn encode(rgb: Vec<Pixel>, native: [u32; 2], size: [u32; 2], request: &Request) -> Result<String> {
        let made = make(rgb, native, size, Want::Picture, request)?;
        assert_eq!(made.digest, None);
        Ok(made.png.unwrap())
    }

    #[test]
    fn blue_green_red_becomes_an_opaque_red_green_blue_picture() {
        // The second pixel is fully transparent, as in a rounded corner.
        let row = [1, 2, 3, 255, 0, 0, 0, 0];
        let rgb = shrink([&row[..]].into_iter(), [2, 1], [2, 1], &request()).unwrap();
        assert_eq!(rgb, [[3, 2, 1], [0, 0, 0]]);
        let (pixels, info) = decode(&encode(rgb, [2, 1], [2, 1], &request()).unwrap());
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
            let first = encode(pattern(native), native, size, &request()).unwrap();
            assert_eq!(first, encode(pattern(native), native, size, &request()).unwrap());
            let mut other = pattern(native);
            other[40 * 45 + 7] = [255, 255, 255];
            assert_ne!(first, encode(other, native, size, &request()).unwrap());
        }
    }

    fn bgra(rgb: &[Pixel]) -> Vec<u8> {
        rgb.iter().flat_map(|[r, g, b]| [*b, *g, *r, 255]).collect()
    }

    #[test]
    fn rows_made_smaller_on_the_way_give_the_same_text_as_the_whole_picture() {
        for (native, size) in [([90, 40], [90, 40]), ([91, 141], [59, 91]), ([33, 150], [32, 40])] {
            let rgb = pattern(native);
            let bytes = bgra(&rgb);
            let rows = bytes.chunks(native[0] as usize * 4);
            let small = shrink(rows, native, size, &request()).unwrap();
            assert_eq!(small.len() as u32, size[0] * size[1]);
            assert_eq!(
                encode(small, native, size, &request()).unwrap(),
                encode(rgb, native, size, &request()).unwrap()
            );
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

    /// Asks for a stop at the third look.
    struct Third(AtomicUsize, Cancel);

    impl Clock for Third {
        fn now(&self) -> Instant {
            if self.0.fetch_add(1, Ordering::Relaxed) == 3 {
                self.1.set();
            }
            Instant::now()
        }

        fn wait(&self, _: &Cancel, _: Duration) {}
    }

    #[test]
    fn a_stop_also_ends_the_packing_between_two_blocks_of_rows() {
        let cancel = Cancel::default();
        let clock = Arc::new(Third(AtomicUsize::new(0), cancel.clone()));
        let request = Request::new(clock.clone(), cancel, Duration::from_secs(60));
        let size = [8, 100 * BLOCK as u32];
        let failure = encode(pattern(size), size, size, &request).unwrap_err();
        assert_eq!(failure.code, Code::Cancelled);
        assert_eq!(clock.0.load(Ordering::Relaxed), 4, "it did not go on");
    }

    /// Odd, tiny and very long pictures of runs and noise, each packed and read again.
    #[test]
    fn a_picture_of_any_shape_comes_back_as_it_was() {
        let mut state = 0x9e37_79b9_u32;
        let mut below = move |limit: u32| {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            (state >> 8) % limit
        };
        let mut sizes = vec![[1, 1], [16_384, 1], [1, 16_384], [16_383, 3], [3, 16_383]];
        sizes.extend((0..150).map(|_| [below(90) + 1, below(70) + 1]));
        for size @ [width, height] in sizes {
            let noise = below(4);
            let mut pixel = [0; 3];
            let native: Vec<Pixel> = (0..width * height)
                .map(|_| {
                    // The more noise, the shorter the runs.
                    if below(8) < noise * noise {
                        pixel = [below(256), below(256), below(3) * 127].map(|value| value as u8);
                    }
                    pixel
                })
                .collect();
            // Rows of the screen, with any alpha.
            let bytes: Vec<u8> = native
                .iter()
                .flat_map(|[r, g, b]| [*b, *g, *r, below(256) as u8])
                .collect();
            let rgb = shrink(bytes.chunks(width as usize * 4), size, size, &request()).unwrap();
            assert!(rgb == native, "{size:?}");
            let (pixels, info) = decode(&encode(rgb, size, size, &request()).unwrap());
            assert!(
                (info.width, info.height) == (width, height) && pixels == native.as_flattened(),
                "{size:?}"
            );
            // And made smaller, before the packing or in it.
            let small = size.map(|side| below(side) + 1);
            let rgb = shrink(bytes.chunks(width as usize * 4), size, small, &request()).unwrap();
            let (pixels, info) = decode(&encode(native, size, small, &request()).unwrap());
            assert!(
                (info.width, info.height) == (small[0], small[1]) && pixels == rgb.as_flattened(),
                "{size:?} {small:?}"
            );
        }
    }

    #[test]
    fn the_digest_is_of_the_very_pixels_in_the_picture() {
        for (native, size) in [([90, 40], [90, 40]), ([90, 40], [30, 13]), ([33, 150], [32, 40])] {
            let made = |want| make(pattern(native), native, size, want, &request()).unwrap();
            let both = made(Want::Both);
            let (pixels, _) = decode(both.png.as_ref().unwrap());
            let shown = Digest::of(pixels.as_chunks().0, size, &request()).unwrap();
            assert_eq!(both.digest, Some(shown));
            assert_eq!(both.png, made(Want::Picture).png);
            let alone = made(Want::Digest);
            assert!(alone.digest == Some(shown) && alone.png.is_none());
        }
    }

    /// What a window hides behind a transparent pixel is in no picture. So it
    /// is no change.
    #[test]
    fn a_digest_tells_no_more_than_the_picture_does() {
        let made = |bytes: &[u8], size| {
            let native = [bytes.len() as u32 / 4, 1];
            let rgb = shrink([bytes].into_iter(), native, size, &request()).unwrap();
            let made = make(rgb, native, size, Want::Both, &request()).unwrap();
            (made.png, made.digest)
        };
        let shown = made(&[1, 2, 3, 255, 0, 0, 0, 255], [2, 1]);
        assert_eq!(shown, made(&[1, 2, 3, 128, 0, 0, 0, 0], [2, 1]));
        let other = made(&[1, 2, 3, 255, 0, 0, 1, 0], [2, 1]);
        assert!(shown.0 != other.0 && shown.1 != other.1);
        // Two native pictures with the same small one.
        let small = [[10, 10, 10, 0, 30, 30, 30, 0], [30, 30, 30, 0, 10, 10, 10, 0]].map(|row| made(&row, [1, 1]));
        assert_eq!(small[0], small[1]);
    }

    #[test]
    fn a_stop_also_ends_the_digest_between_two_blocks_of_rows() {
        let cancel = Cancel::default();
        let clock = Arc::new(Third(AtomicUsize::new(0), cancel.clone()));
        let request = Request::new(clock.clone(), cancel, Duration::from_secs(60));
        let size = [8, 100 * BLOCK as u32];
        let failure = make(pattern(size), size, size, Want::Digest, &request).err().unwrap();
        assert_eq!(failure.code, Code::Cancelled);
        assert_eq!(clock.0.load(Ordering::Relaxed), 4, "it did not go on");
    }

    /// A plain area, a page of text, a window with both and a gradient, and a
    /// photograph of noise on soft light.
    fn scenes([width, height]: [u32; 2]) -> [Vec<Pixel>; 4] {
        let mut state = 7_u32;
        let mut next = move || {
            state = state.wrapping_mul(48_271) % 0x7fff_ffff;
            state >> 8
        };
        // Seven rows of five pixels for each letter, as in a small font.
        let letters: Vec<[u32; 7]> = (0..26).map(|_| std::array::from_fn(|_| next() % 32)).collect();
        // Words of two to nine letters from a small vocabulary, then a space.
        let words: Vec<Vec<usize>> = (0..300)
            .map(|_| (0..2 + next() % 8).map(|_| next() as usize % 26).chain([26]).collect())
            .collect();
        let mut page = Vec::new();
        while page.len() < (width / 6 + 1) as usize * (height / 12 + 1) as usize {
            page.extend_from_slice(&words[next() as usize % words.len()]);
        }
        let grain: Vec<u32> = (0..width * height).map(|_| next()).collect();
        let text = |x: u32, y: u32| {
            let letter = letters.get(page[(y / 12 * (width / 6 + 1) + x / 6) as usize]);
            letter.is_some_and(|rows| y % 12 < 7 && x % 6 < 5 && rows[y as usize % 12] >> (x % 6) & 1 == 1)
        };
        let paint =
            |pixel: &dyn Fn(u32, u32) -> Pixel| (0..width * height).map(|n| pixel(n % width, n / width)).collect();
        let ink = |x, y, paper| if text(x, y) { [32; 3] } else { paper };
        [
            paint(&|x, y| {
                if (40..90).contains(&x) && (30..60).contains(&y) {
                    [0, 95, 184]
                } else {
                    [243; 3]
                }
            }),
            paint(&|x, y| ink(x, y, [255; 3])),
            paint(&|x, y| match (x, y) {
                (_, 0..20) => [(x * 255 / width) as u8, 120, (y * 6) as u8],
                (0..60, _) => ink(x, y, [230, 232, 240]),
                _ if (x / 40 + y / 40) % 3 == 0 => ink(x, y, [255; 3]),
                _ => [250; 3],
            }),
            paint(&|x, y| {
                let grain = grain[(y * width + x) as usize];
                [40, 90, 60].map(|base| (base + (x + y) / 5 + (grain & 3)) as u8)
            }),
        ]
    }

    /// The client uploads these files, so quicker packing must not make them larger.
    #[test]
    fn the_quick_setting_packs_as_small_as_the_thorough_one() {
        let size = [320, 200];
        let mut sums = [0, 0];
        for (index, rgb) in scenes(size).iter().enumerate() {
            let quick = pack(rgb, size, &request()).unwrap();
            assert_eq!(decode(&STANDARD.encode(&quick)).0, rgb.as_flattened());
            let mut thorough = Vec::new();
            let mut encoder = png::Encoder::new(&mut thorough, size[0], size[1]);
            encoder.set_color(png::ColorType::Rgb);
            encoder.set_compression(png::Compression::Balanced);
            let mut writer = encoder.write_header().unwrap();
            writer.write_image_data(rgb.as_flattened()).unwrap();
            writer.finish().unwrap();
            let lengths = [quick.len(), thorough.len()];
            // One picture alone may come out a little worse.
            assert!(lengths[0] * 100 <= lengths[1] * 107, "scene {index}: {lengths:?}");
            sums = [sums[0] + lengths[0], sums[1] + lengths[1]];
        }
        assert!(sums[0] <= sums[1], "{sums:?}");
    }

    #[test]
    fn a_smaller_picture_is_a_mean_and_not_a_sample() {
        // One black column in three: every pixel left must show some of it.
        let native = [300, 30];
        let rgb = (0..9000).map(|n| if n % 3 == 0 { [0; 3] } else { [240; 3] }).collect();
        let (pixels, _) = decode(&encode(rgb, native, [100, 10], &request()).unwrap());
        assert_eq!(pixels.len(), 3000);
        assert!(pixels.iter().all(|value| (100..230).contains(value)));
    }

    #[test]
    fn only_the_three_needed_parts_are_written() {
        let bytes = STANDARD.decode(encode(pattern([64, 64]), [64, 64], [64, 64], &request()).unwrap());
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
        assert!(encode(short, [10, 10], [10, 10], &request()).is_err());
        assert!(encode(Vec::new(), [0, 0], [1, 1], &request()).is_err());
        // Nor one between the two sizes.
        assert!(encode(pattern([9, 9]), [10, 10], [5, 5], &request()).is_err());
        let row = [0; 40];
        let rows = std::iter::repeat_n(&row[..], 9);
        assert_eq!(shrink(rows, [10, 10], [5, 5], &request()), Err(PARTIAL));
    }
}
