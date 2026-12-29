//! Says whether two pictures of a window show the same, without the pictures.
//! Before an input the client wants a new picture only to compare it with the
//! one that was approved.
//!
//! A window can show whatever its program likes, so this is SHA-256 and not a
//! quicker sum. The digest is as private as the picture: whoever guesses what
//! a window showed can prove it with this. It goes to the client, which keeps
//! it in memory, and into no log, event, error or result.
use super::image::{BLOCK, PARTIAL};
use crate::{
    desktop_driver::{request::Request, wire::Result},
    resample::Pixel,
};
use ring::digest::{Context, SHA256};
use std::fmt;

/// In `hello`. A client asks for no digest where it is missing.
pub(crate) const CAPABILITY: &str = "nativeCaptureDigestV1";
/// The rule below. It is in the digest and in front of it, so two rules never
/// agree. Another rule needs another name.
const RULE: &str = "vayun-pixels-1";

/// The two ways to ask for one, as `digest` of a `capture`.
pub(crate) const BESIDE: &str = "beside";
pub(crate) const ONLY: &str = "only";

/// Equal for two pictures of the same size with the same pixels, and for no
/// others.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct Digest([u8; 32]);

impl fmt::Debug for Digest {
    fn fmt(&self, to: &mut fmt::Formatter<'_>) -> fmt::Result {
        to.write_str("Digest(..)")
    }
}

impl Digest {
    /// The rule, both sides and the number of bytes come first. Then each row
    /// is a one and its pixels, or only a zero if it is like the row above.
    /// Every picture can be made again from that, so no two of them give the
    /// same bytes. Most rows of a window need no more than the zero.
    pub(super) fn of(rgb: &[Pixel], [width, height]: [u32; 2], request: &Request) -> Result<Self> {
        if rgb.is_empty() || (width as usize).checked_mul(height as usize) != Some(rgb.len()) {
            return Err(PARTIAL);
        }
        let mut hash = Context::new(&SHA256);
        hash.update(RULE.as_bytes());
        hash.update(&width.to_be_bytes());
        hash.update(&height.to_be_bytes());
        hash.update(&(rgb.as_flattened().len() as u64).to_be_bytes());
        let mut above = &[][..];
        for (index, row) in rgb.chunks(width as usize).enumerate() {
            if index % BLOCK == 0 {
                request.check()?;
            }
            let row = row.as_flattened();
            if row == above {
                hash.update(&[0]);
            } else {
                hash.update(&[1]);
                hash.update(row);
            }
            above = row;
        }
        let mut digest = [0; 32];
        digest.copy_from_slice(hash.finish().as_ref());
        Ok(Self(digest))
    }

    pub(super) fn text(&self) -> String {
        use fmt::Write;
        let mut text = format!("{RULE}:");
        for byte in self.0 {
            let _ = write!(text, "{byte:02x}");
        }
        text
    }

    /// Only exactly what `text` writes.
    pub(crate) fn read(text: &str) -> Option<Self> {
        let (pairs, []) = text.strip_prefix(RULE)?.strip_prefix(':')?.as_bytes().as_chunks::<2>() else {
            return None;
        };
        let half = |c: u8| match c {
            b'0'..=b'9' => Some(c - b'0'),
            b'a'..=b'f' => Some(c - b'a' + 10),
            _ => None,
        };
        let mut digest = [0; 32];
        if pairs.len() != digest.len() {
            return None;
        }
        for (byte, [high, low]) in digest.iter_mut().zip(pairs) {
            *byte = half(*high)? << 4 | half(*low)?;
        }
        Some(Self(digest))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::desktop_driver::{capture::image, request::fake::Manual, wire::Code};
    use std::{collections::HashMap, time::Duration};

    fn request() -> Request {
        Manual::new().request(Duration::from_secs(1)).0
    }

    fn of(rgb: &[Pixel], size: [u32; 2]) -> Digest {
        Digest::of(rgb, size, &request()).unwrap()
    }

    /// The picture as the client got it before there was a digest.
    fn png(rgb: &[Pixel], size: [u32; 2]) -> String {
        let made = image::make(rgb.to_vec(), size, size, image::Want::Picture, &request());
        made.unwrap().png.unwrap()
    }

    /// Two pictures have the same digest exactly if they have the same PNG.
    fn agree(pictures: impl IntoIterator<Item = (Vec<Pixel>, [u32; 2])>) -> usize {
        let (mut files, mut digests) = (HashMap::new(), HashMap::new());
        let mut count = 0;
        for (rgb, size) in pictures {
            let (file, digest) = (png(&rgb, size), of(&rgb, size));
            assert_eq!(*files.entry(file.clone()).or_insert(digest), digest);
            assert_eq!(*digests.entry(digest.text()).or_insert(file.clone()), file);
            count += 1;
        }
        assert_eq!(files.len(), digests.len());
        assert!(files.len() <= count);
        files.len()
    }

    #[test]
    fn the_rule_stays_what_its_name_says() {
        let (a, b) = ([[1, 2, 3], [4, 5, 6], [7, 8, 9]], [[0; 3], [255; 3], [9, 8, 7]]);
        // Made by another program from the text of the rule.
        let expected = "vayun-pixels-1:13235db2c8dacc279cef9bd74f7bb94df71e21e9a56193de5a74ddfaca787756";
        assert_eq!(of([a, a, b, a].as_flattened(), [3, 4]).text(), expected);
    }

    #[test]
    fn every_pixel_and_every_colour_of_it_counts() {
        // Rows that are the same and rows that are not, as in a window.
        let size = [9, 12];
        let first: Vec<Pixel> = (0..108).map(|n| [(n / 27) as u8, 9, 200]).collect();
        let changed = (0..first.len() * 3).flat_map(|at| {
            [1, 0x80].map(|bit| {
                let mut other = first.clone();
                other[at / 3][at % 3] ^= bit;
                other
            })
        });
        let all: Vec<_> = [first.clone(), first.clone()].into_iter().chain(changed).collect();
        let count = all.len() - 1;
        assert_eq!(agree(all.into_iter().map(|rgb| (rgb, size))), count);
    }

    #[test]
    fn every_small_picture_of_two_colours_has_its_own() {
        // Also those with the same bytes in another shape.
        let shapes = [1, 2, 3, 4, 6, 8]
            .into_iter()
            .flat_map(|w| (1..=8 / w).map(move |h| [w, h]));
        let mut count = 0;
        let mut all = Vec::new();
        for size in shapes {
            let pixels = size[0] * size[1];
            for bits in 0..1_u32 << pixels {
                let rgb = (0..pixels).map(|at| [(bits >> at & 1) as u8; 3]).collect::<Vec<_>>();
                all.push((rgb, size));
                count += 1;
            }
        }
        assert_eq!(agree(all), count);
    }

    #[test]
    fn moved_and_repeated_rows_are_not_the_same() {
        // All pictures of up to five rows out of three kinds.
        let kinds: [[Pixel; 2]; 3] = [[[0; 3]; 2], [[1; 3]; 2], [[0; 3], [1; 3]]];
        let mut all = Vec::new();
        for height in 1..=5 {
            for mut number in 0..3_usize.pow(height) {
                let mut rgb = Vec::new();
                for _ in 0..height {
                    rgb.extend(kinds[number % 3]);
                    number /= 3;
                }
                all.push((rgb, [2, height]));
            }
        }
        let count = all.len();
        assert_eq!(agree(all), count);
    }

    #[test]
    fn a_picture_that_is_not_whole_has_none() {
        for (count, size) in [
            (11, [3, 4]),
            (13, [3, 4]),
            (0, [0, 0]),
            (0, [3, 4]),
            (12, [u32::MAX; 2]),
        ] {
            let failure = Digest::of(&vec![[0; 3]; count], size, &request()).unwrap_err();
            assert_eq!(failure.code, Code::ObservationUnavailable, "{count} {size:?}");
        }
    }

    #[test]
    fn a_stop_ends_it() {
        let (request, cancel) = Manual::new().request(Duration::from_secs(1));
        cancel.set();
        let failure = Digest::of(&[[0; 3]; 12], [3, 4], &request).unwrap_err();
        assert_eq!(failure.code, Code::Cancelled);
    }

    #[test]
    fn only_its_own_text_is_read_back() {
        let digest = of(&[[1, 2, 3]], [1, 1]);
        let text = digest.text();
        assert_eq!(Digest::read(&text), Some(digest));
        let hex = text.strip_prefix("vayun-pixels-1:").unwrap();
        assert_eq!(hex.len(), 64);
        for wrong in [
            String::new(),
            hex.to_owned(),
            text.to_uppercase(),
            format!("vayun-pixels-1:{}", hex.to_uppercase()),
            format!("vayun-pixels-2:{hex}"),
            format!("vayun-pixels-11{hex}"),
            format!("vayun-pixels-1:{}", &hex[2..]),
            format!("vayun-pixels-1:{}", &hex[1..]),
            format!("vayun-pixels-1:{hex}00"),
            format!("vayun-pixels-1: {}", &hex[1..]),
            format!("vayun-pixels-1:+{}", &hex[1..]),
            format!("vayun-pixels-1:{}é", &hex[2..]),
            format!("{text}\n"),
            format!(" {text}"),
        ] {
            assert_eq!(Digest::read(&wrong), None, "{wrong}");
        }
    }

    #[test]
    fn it_is_not_in_debug_output() {
        let digest = of(&[[1, 2, 3]], [1, 1]);
        assert_eq!(format!("{digest:?}"), "Digest(..)");
    }
}
