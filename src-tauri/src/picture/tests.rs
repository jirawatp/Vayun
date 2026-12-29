use super::{pixels::Bgr, scale::Filter, *};
use std::cell::Cell;
use windows::Win32::System::Com::{
    CoGetApartmentType, CoInitializeEx, CoUninitialize, APTTYPE, APTTYPEQUALIFIER, APTTYPE_MAINSTA, APTTYPE_MTA,
    APTTYPE_STA, COINIT_APARTMENTTHREADED, COINIT_MULTITHREADED,
};

fn go() -> bool {
    false
}

fn png(size: [u32; 2], color: png::ColorType, data: &[u8]) -> Vec<u8> {
    let mut file = Vec::new();
    let mut encoder = png::Encoder::new(&mut file, size[0], size[1]);
    encoder.set_color(color);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.write_header().unwrap().write_image_data(data).unwrap();
    file
}

/// Blue, green, red and alpha of a soft picture, as a JPEG keeps it well.
fn soft([width, height]: [u32; 2]) -> Vec<u8> {
    (0..height)
        .flat_map(|y| {
            (0..width)
                .flat_map(move |x| [x * 255 / width, y * 255 / height, 255 - x * 255 / width, 255].map(|v| v as u8))
        })
        .collect()
}

/// What no JPEG makes small.
fn noise([width, height]: [u32; 2]) -> Vec<u8> {
    let mut state = 0x2545_f491_u32;
    (0..width * height * 4)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            (state >> 24) as u8
        })
        .collect()
}

fn bgra(data: &[u8], [width, height]: [u32; 2]) -> Source<'_> {
    Source::Pixels {
        data,
        width,
        height,
        order: Order::Bgra,
    }
}

fn seen(jpeg: &Jpeg) -> Bgr {
    let picture = wic::Codec::open().unwrap().decode(jpeg.bytes()).unwrap();
    assert_eq!(picture.size, jpeg.size());
    picture
}

/// The mean and the largest difference of two pictures of one size.
fn apart(a: &Bgr, b: &Bgr) -> (f64, u8) {
    assert!(a.size == b.size && a.data.len() == b.data.len());
    let off = || a.data.iter().zip(&b.data).map(|(a, b)| a.abs_diff(*b));
    let sum: u64 = off().map(u64::from).sum();
    (sum as f64 / a.data.len() as f64, off().max().unwrap())
}

/// Each marker of a JPEG with its content, read apart from jfif.rs.
fn markers(jpeg: &[u8]) -> Vec<(u8, &[u8])> {
    let mut found = Vec::new();
    let mut at = 2;
    while jpeg[at..] != [0xff, 0xd9] {
        assert_eq!(jpeg[at], 0xff);
        let end = at + 2 + usize::from(u16::from_be_bytes([jpeg[at + 2], jpeg[at + 3]]));
        found.push((jpeg[at + 1], &jpeg[at + 4..end]));
        at = end;
        if found.last().unwrap().0 == 0xda {
            while jpeg[at] != 0xff || matches!(jpeg[at + 1], 0 | 0xd0..=0xd7) {
                at += 1;
            }
        }
    }
    found
}

#[test]
fn first_sizes_are_pillows() {
    // What Image.thumbnail of Pillow 13 gave, for both boxes of voice_screen.py.
    for (source, task, screen) in [
        ([1280, 720], [640, 360], [960, 540]),
        ([2560, 1600], [576, 360], [864, 540]),
        ([300, 200], [300, 200], [300, 200]),
        ([1279, 801], [575, 360], [862, 540]),
        ([1001, 1], [640, 1], [960, 1]),
        ([1, 1001], [1, 360], [1, 540]),
        ([641, 360], [640, 359], [641, 360]),
        ([640, 361], [638, 360], [640, 361]),
        ([961, 541], [639, 360], [959, 540]),
        ([37, 1280], [10, 360], [16, 540]),
        ([1280, 37], [640, 19], [960, 28]),
        ([5000, 3], [640, 1], [960, 1]),
    ] {
        assert_eq!(Recipe::VOICE_TASK.fit.size(source), task, "{source:?}");
        assert_eq!(Recipe::VOICE_SCREEN.fit.size(source), screen, "{source:?}");
    }
    // live_brain.cheaper.
    for (source, longest, sent) in [
        ([2000, 1000], 1000, [1000, 500]),
        ([1279, 801], 1000, [1000, 626]),
        ([1280, 3], 640, [640, 2]),
        ([1277, 719], 641, [641, 361]),
        ([5, 1280], 1024, [4, 1024]),
        ([900, 700], 1000, [900, 700]),
        ([900, 700], 0, [900, 700]),
    ] {
        assert_eq!(Recipe::realtime(longest).fit.size(source), sent, "{source:?}");
    }
    // live_brain.within_limit.
    let mut size = [1279, 801];
    for sent in [
        [959, 601],
        [719, 451],
        [539, 338],
        [404, 254],
        [303, 190],
        [227, 142],
        [170, 106],
    ] {
        size = size.map(three_quarters);
        assert_eq!(size, sent);
    }
    assert_eq!([2, 3].map(three_quarters), [2, 2]);
    assert_eq!(three_quarters(1), 1);
    // A recipe that names no size still gives a picture.
    assert_eq!(Fit::Longest(0).size([5, 9]), [1, 1]);
    assert_eq!(Fit::Within(0, 0).size([5, 9]), [1, 1]);
}

#[test]
fn a_size_is_never_larger_than_the_window() {
    for width in 1..90 {
        for height in 1..90 {
            for fit in [Fit::Same, Fit::Longest(41), Fit::Within(33, 18), Fit::Within(17, 64)] {
                let [w, h] = fit.size([width, height]);
                assert!((1..=width).contains(&w) && (1..=height).contains(&h));
                match fit {
                    Fit::Same => assert_eq!([w, h], [width, height]),
                    Fit::Longest(most) => assert!(w.max(h) <= most),
                    Fit::Within(a, b) => assert!(w <= a && h <= b),
                }
            }
        }
    }
}

#[test]
fn limits_are_those_of_python() {
    for recipe in [Recipe::VOICE_TASK, Recipe::VOICE_SCREEN] {
        assert_eq!((recipe.max_bytes, recipe.qualities), (196_608, &[60][..]));
    }
    // What the realtime connection takes, in base64.
    let most = crate::native_voice::realtime::brain::PICTURE_B64_MAX;
    for recipe in [Recipe::realtime(0), Recipe::realtime(1000)] {
        assert!(recipe.max_bytes.div_ceil(3) * 4 <= most && (recipe.max_bytes + 1).div_ceil(3) * 4 > most);
    }
    for (chars, recipe) in [(768 * 1024, Recipe::CHAT), (192 * 1024, Recipe::CHAT_COMPACT)] {
        let url = |bytes: usize| "data:image/jpeg;base64,".len() + bytes.div_ceil(3) * 4;
        assert!(url(recipe.max_bytes) <= chars && url(recipe.max_bytes + 1) > chars);
        assert_eq!(recipe.fit, Fit::Same);
    }
}

#[test]
fn pixels_are_scaled_as_pillow_scales_them() {
    let size = [13, 9];
    let data = (0..9u32)
        .flat_map(|y| (0..13u32).flat_map(move |x| (0..3u32).map(move |c| x * x * 7 + y * 31 + c * 53 + x * y * 11)))
        .map(|v| v as u8)
        .collect();
    let picture = Bgr { data, size };
    // Image.resize((5, 4)) of Pillow 13.
    let bicubic = [
        39, 94, 153, 104, 160, 149, 137, 151, 114, 126, 172, 103, 154, 116, 147, 137, 167, 167, 143, 143, 110, 90, 153,
        105, 120, 150, 95, 130, 109, 141, 137, 128, 92, 132, 129, 131, 125, 108, 134, 111, 141, 131, 129, 136, 127,
        137, 115, 131, 140, 162, 142, 97, 140, 109, 102, 148, 130, 88, 123, 129,
    ];
    let lanczos = [
        34, 92, 156, 103, 162, 151, 141, 153, 110, 126, 173, 104, 153, 113, 147, 143, 170, 169, 147, 143, 109, 79, 154,
        105, 123, 150, 92, 130, 107, 147, 136, 128, 91, 132, 125, 131, 126, 107, 132, 111, 139, 132, 134, 141, 124,
        138, 114, 130, 135, 168, 144, 99, 139, 108, 104, 148, 131, 85, 121, 128,
    ];
    for (filter, data) in [(Filter::Bicubic, bicubic), (Filter::Lanczos, lanczos)] {
        let pillow = Bgr {
            data: data.to_vec(),
            size: [5, 4],
        };
        assert!(
            apart(&scale::scale(&picture, [5, 4], filter), &pillow).1 <= 1,
            "{filter:?}"
        );
        // One side only, no side, and down to one pixel.
        for size in [[13, 4], [5, 9], [1, 1]] {
            let out = scale::scale(&picture, size, filter);
            assert!(out.size == size && out.data.len() == (size[0] * size[1] * 3) as usize);
        }
        assert!(scale::scale(&picture, [13, 9], filter).data == picture.data);
        // A flat picture stays flat to its edges.
        let flat = Bgr {
            data: [9, 130, 251].repeat(131 * 57),
            size: [131, 57],
        };
        assert!(scale::scale(&flat, [47, 31], filter).data == [9, 130, 251].repeat(47 * 31));
    }
}

#[test]
fn a_point_goes_to_the_window_and_back() {
    let mut pairs = vec![
        ([1279, 801], [575, 360]),
        ([1277, 719], [641, 361]),
        ([1280, 720], [640, 360]),
        ([8191, 2047], [959, 239]),
        ([5000, 3], [640, 1]),
    ];
    for source in (1..60).step_by(2) {
        pairs.extend((1..=source).map(|sent| ([source, 61 - source.min(60)], [sent, 1])));
    }
    for (source, sent) in pairs {
        let map = Map { source, sent };
        for axis in 0..2 {
            let at = |v: u32| if axis == 0 { [v, 0] } else { [0, v] };
            let factor = f64::from(source[axis]) / f64::from(sent[axis]);
            for v in 0..sent[axis] {
                let there = map.to_source(at(v)).unwrap()[axis];
                assert!(there < source[axis]);
                // The pixel under the exact middle, and the same sent pixel again.
                assert!((f64::from(there) + 0.5 - (f64::from(v) + 0.5) * factor).abs() <= 0.5 + 1e-9);
                assert_eq!(map.to_sent(at(there)).unwrap()[axis], v, "{map:?}");
            }
            for v in 0..source[axis] {
                let here = map.to_sent(at(v)).unwrap()[axis];
                assert!(here < sent[axis]);
                // A trip there and back stays inside the one pixel that was sent.
                let again = map.to_source(at(here)).unwrap()[axis];
                assert!(f64::from(again.abs_diff(v)) <= factor / 2. + 0.5, "{map:?} {v}");
            }
            assert_eq!(map.to_source(at(sent[axis])), None);
            assert_eq!(map.to_sent(at(source[axis])), None);
            assert_eq!(map.to_source(at(u32::MAX)), None);
        }
    }
    // Nothing moves in a picture of the window's own size.
    let map = Map {
        source: [1279, 801],
        sent: [1279, 801],
    };
    for point in [[0, 0], [1278, 800], [640, 399]] {
        assert!(map.to_source(point) == Some(point) && map.to_sent(point) == Some(point));
    }
}

#[test]
fn a_control_is_found_where_the_sent_picture_shows_it() {
    let size = [1277, 719];
    for [left, top] in [[3, 5], [1251, 691]] {
        let mut data = [255, 255, 255, 255].repeat((size[0] * size[1]) as usize);
        for y in top..top + 21 {
            for x in left..left + 21 {
                let at = ((y * size[0] + x) * 4) as usize;
                data[at..at + 3].fill(0);
            }
        }
        for recipe in [Recipe::VOICE_TASK, Recipe::realtime(641), Recipe::realtime(0)] {
            let jpeg = encode(bgra(&data, size), &recipe, &go).unwrap();
            let shown = seen(&jpeg);
            let dark: Vec<_> = (0..)
                .zip(shown.data.as_chunks::<3>().0)
                .filter(|(_, pixel)| pixel[1] < 128)
                .map(|(at, _)| [at % shown.size[0], at / shown.size[0]])
                .collect();
            let middle = [0, 1].map(|axis| dark.iter().map(|at| at[axis]).sum::<u32>() / dark.len() as u32);
            let there = jpeg.map().to_source(middle).unwrap();
            for (at, wanted) in there.into_iter().zip([left + 10, top + 10]) {
                assert!(at.abs_diff(wanted) <= 2, "{there:?} is not {:?}", [left + 10, top + 10]);
            }
        }
    }
}

#[test]
fn a_jpeg_shows_the_window_at_every_kind_of_size() {
    for size in [[1, 1], [2, 1], [1, 9], [17, 33], [255, 101], [641, 359]] {
        // Two pixels share one color, so the smallest sizes are of one color.
        let small = size[0].min(size[1]) < 16;
        let data = if small {
            [200, 90, 30, 255].repeat((size[0] * size[1]) as usize)
        } else {
            soft(size)
        };
        let source = pixels::read(bgra(&data, size), Alpha::Ignore).unwrap();
        let jpeg = encode(bgra(&data, size), &Recipe::CHAT, &go).unwrap();
        let (mean, most) = apart(&seen(&jpeg), &source);
        assert!(mean < 3. && most < 40, "{size:?} {mean} {most}");
        assert_eq!(
            jpeg.map(),
            Map {
                source: size,
                sent: size
            }
        );
    }
    let size = [1279, 801];
    let data = soft(size);
    let full = pixels::read(bgra(&data, size), Alpha::Ignore).unwrap();
    for (recipe, sent) in [
        (Recipe::VOICE_TASK, [575, 360]),
        (Recipe::VOICE_SCREEN, [862, 540]),
        (Recipe::realtime(1000), [1000, 626]),
        (Recipe::realtime(0), size),
        (Recipe::CHAT_COMPACT, size),
    ] {
        let jpeg = encode(bgra(&data, size), &recipe, &go).unwrap();
        assert!(jpeg.size() == sent && jpeg.bytes().len() <= recipe.max_bytes);
        let wanted = scale::scale(&full, sent, recipe.filter);
        let (mean, most) = apart(&seen(&jpeg), &wanted);
        assert!(mean < 3. && most < 40, "{sent:?} {mean} {most}");
    }
}

#[test]
fn a_png_and_its_pixels_give_one_picture() {
    let size = [63, 35];
    let data = soft(size);
    let rgba: Vec<u8> = data
        .as_chunks::<4>()
        .0
        .iter()
        .flat_map(|&[b, g, r, a]| [r, g, b, a])
        .collect();
    let rgb: Vec<u8> = rgba
        .as_chunks::<4>()
        .0
        .iter()
        .flat_map(|&[r, g, b, _]| [r, g, b])
        .collect();
    let made = |source| encode(source, &Recipe::CHAT, &go).unwrap();
    let wanted = made(bgra(&data, size));
    let same = [
        made(Source::Pixels {
            data: &rgba,
            width: size[0],
            height: size[1],
            order: Order::Rgba,
        }),
        made(Source::Png(&png(size, png::ColorType::Rgba, &rgba))),
        made(Source::Png(&png(size, png::ColorType::Rgb, &rgb))),
    ];
    for jpeg in same {
        assert!(jpeg.bytes() == wanted.bytes() && jpeg.print() == wanted.print());
    }
    let gray: Vec<u8> = (0..63 * 35).map(|at| (at % 63 * 4) as u8).collect();
    let shown = pixels::read(Source::Png(&png(size, png::ColorType::Grayscale, &gray)), Alpha::Ignore).unwrap();
    assert!(shown
        .data
        .as_chunks::<3>()
        .0
        .iter()
        .zip(&gray)
        .all(|(pixel, gray)| pixel == &[*gray; 3]));
}

#[test]
fn alpha_is_left_out_or_laid_on_white_as_in_python() {
    // Red, green, blue and alpha, then what Pillow made of it on white.
    let pixels = [[200, 100, 0, 255], [200, 100, 0, 0], [200, 100, 0, 128], [1, 2, 3, 77]];
    let on_white = [[200, 100, 0], [255, 255, 255], [227, 177, 127], [178, 179, 179]];
    let rgba = pixels.concat();
    let file = png([4, 1], png::ColorType::Rgba, &rgba);
    let sources = || {
        let raw = Source::Pixels {
            data: &rgba,
            width: 4,
            height: 1,
            order: Order::Rgba,
        };
        [Source::Png(&file), raw]
    };
    let rgb = |bgr: Bgr| -> Vec<[u8; 3]> { bgr.data.as_chunks::<3>().0.iter().map(|&[b, g, r]| [r, g, b]).collect() };
    for source in sources() {
        assert_eq!(rgb(pixels::read(source, Alpha::OnWhite).unwrap()), on_white);
    }
    for source in sources() {
        let kept = pixels.map(|[r, g, b, _]| [r, g, b]);
        assert_eq!(rgb(pixels::read(source, Alpha::Ignore).unwrap()), kept);
    }
}

#[test]
fn nothing_but_the_picture_is_in_the_file() {
    let size = [321, 181];
    let jpeg = encode(bgra(&soft(size), size), &Recipe::VOICE_TASK, &go).unwrap();
    let parts = markers(jpeg.bytes());
    for (kind, content) in &parts {
        match kind {
            // No preview: the last two bytes are its width and height.
            0xe0 => assert!(content.len() == 14 && content.starts_with(b"JFIF\0") && content.ends_with(&[0, 0])),
            // Eight bits, and the width and height that were asked for.
            0xc0 => {
                assert_eq!(content[..6], [8, 0, 181, 1, 65, 3]);
                // Color at half the size, as Pillow writes it.
                assert_eq!([content[7], content[10], content[13]], [0x22, 0x11, 0x11]);
            }
            0xdb | 0xc4 | 0xdd | 0xda => {}
            other => panic!("marker {other:x}"),
        }
    }
    assert_eq!(parts.iter().filter(|(kind, _)| *kind == 0xc0).count(), 1);
}

#[test]
fn what_an_encoder_adds_is_taken_out() {
    let part = |kind: u8, content: &[u8]| {
        let length = u16::try_from(content.len() + 2).unwrap().to_be_bytes();
        [&[0xff, kind][..], &length, content].concat()
    };
    let start = b"\xff\xd8".to_vec();
    let jfif = part(0xe0, b"JFIF\0\x01\x01\x01\0\x60\0\x60\0\0");
    let table = part(0xdb, &[7; 65]);
    let frame = part(0xc0, &[8, 0, 2, 0, 3, 3, 1, 0x22, 0, 2, 0x11, 1, 3, 0x11, 1]);
    let scan = [
        part(0xda, &[3, 1, 0, 2, 17, 3, 17, 0, 63, 0]),
        b"ab\xff\0c\xff\xd1d".to_vec(),
    ]
    .concat();
    let end = b"\xff\xd9".to_vec();
    let clean = [&start, &jfif, &table, &frame, &scan, &end].map(Vec::as_slice).concat();
    assert_eq!(jfif::plain(&clean, [3, 2]).as_deref(), Some(&clean[..]));
    let extra = [
        part(0xe0, b"JFXX\0\x13preview"),
        part(0xe0, b"JFIF\0\x01\x01\x01\0\x60\0\x60\x01\x01abc"),
        part(0xe1, b"Exif\0\0where and when"),
        part(0xe1, b"http://ns.adobe.com/xap/1.0/\0who"),
        part(0xe2, b"ICC_PROFILE\0the screen"),
        part(0xed, b"Photoshop"),
        part(0xfe, b"a comment"),
    ];
    for extra in &extra {
        for full in [
            [&start, extra, &jfif, &table, &frame, &scan, &end],
            [&start, &jfif, &table, extra, &frame, &scan, &end],
            [&start, &jfif, &table, &frame, extra, &scan, &end],
            [&start, &jfif, &table, &frame, &scan, extra, &end],
        ] {
            let full = full.map(Vec::as_slice).concat();
            assert_eq!(jfif::plain(&full, [3, 2]).as_deref(), Some(&clean[..]));
        }
    }
    // Another size, a second picture or bytes behind it, and every cut.
    assert_eq!(jfif::plain(&clean, [2, 3]), None);
    for bad in [
        [&clean[..], &clean].concat(),
        [&clean[..], b"x"].concat(),
        [&start, &jfif, &table, &frame, &frame, &scan, &end]
            .map(Vec::as_slice)
            .concat(),
        [&start, &jfif, &table, &scan, &end].map(Vec::as_slice).concat(),
        [&start, &jfif, &table, &frame, &end].map(Vec::as_slice).concat(),
        [&start[..], b"\xff\xe1\0\x01", &clean[2..]].concat(),
    ] {
        assert_eq!(jfif::plain(&bad, [3, 2]), None);
    }
    for cut in 0..clean.len() {
        assert_eq!(jfif::plain(&clean[..cut], [3, 2]), None);
    }
}

#[test]
fn a_picture_is_the_same_only_if_nothing_changed() {
    let size = [639, 361];
    let mut data = soft(size);
    let made = |data: &[u8]| encode(bgra(data, size), &Recipe::VOICE_TASK, &go).unwrap();
    let first = made(&data);
    assert!(made(&data).bytes() == first.bytes() && made(&data).print() == first.print());
    // A caret, one pixel wide.
    let before = Print::of(&data);
    for y in 100..116 {
        data[(y * 639 + 200) * 4..][..3].fill(0);
    }
    assert!(made(&data).print() != first.print() && Print::of(&data) != before);
}

#[test]
fn the_ladder_ends_under_the_limit_or_without_a_picture() {
    let size = [901, 701];
    let data = noise(size);
    let sent = |recipe: &Recipe| encode(bgra(&data, size), recipe, &go);
    let fitted = sent(&Recipe::realtime(0)).unwrap();
    assert!(fitted.bytes().len() <= 150_000);
    // Quality alone is not enough for noise. The shape and the way back stay.
    let [w, h] = fitted.size();
    assert!(w < 901 && (f64::from(w) / f64::from(h) - 901. / 701.).abs() < 0.02);
    assert_eq!(fitted.map().source, size);
    seen(&fitted);
    // A chat model's points are pixels of the window, so its picture never shrinks.
    let compact = Recipe {
        max_bytes: 30_000,
        ..Recipe::CHAT_COMPACT
    };
    assert_eq!(sent(&compact).err(), Some(Refused::OverLimit));
    let tight = |max_bytes| Recipe {
        max_bytes,
        ..Recipe::realtime(0)
    };
    assert_eq!(sent(&tight(0)).err(), Some(Refused::OverLimit));
    assert_eq!(sent(&tight(400)).err(), Some(Refused::OverLimit));
    // The limit is exact.
    let whole = Recipe {
        max_bytes: usize::MAX,
        ..Recipe::CHAT
    };
    let length = sent(&whole).unwrap().bytes().len();
    let one = |max_bytes| Recipe {
        qualities: &[85],
        max_bytes,
        ..Recipe::CHAT
    };
    assert_eq!(sent(&one(length)).unwrap().bytes().len(), length);
    assert_eq!(sent(&one(length - 1)).err(), Some(Refused::OverLimit));
}

/// Runs with an encoder of its own, as the one of Wine has a single quality.
#[test]
fn the_ladder_takes_the_steps_of_python_in_their_order() {
    let full = Bgr {
        data: noise([127, 81])
            .as_chunks::<4>()
            .0
            .iter()
            .flat_map(|p| [p[0], p[1], p[2]])
            .collect(),
        size: [127, 81],
    };
    let climb = |recipe: &Recipe, fits: usize| {
        let tries = std::cell::RefCell::new(Vec::new());
        let made = first_that_fits(&full, recipe, &go, &|picture, quality| {
            // Each try is made from the full picture, not from the last try.
            let wanted = scale::scale(&full, picture.size, recipe.filter);
            assert!(picture.data == wanted.data);
            let mut tries = tries.borrow_mut();
            tries.push((picture.size, quality));
            Ok((tries.len() == fits).then(|| vec![quality]))
        });
        (made, tries.into_inner())
    };
    // live_brain.within_limit.
    let sizes = [
        [127, 81],
        [95, 61],
        [71, 46],
        [53, 34],
        [40, 26],
        [30, 20],
        [22, 15],
        [16, 11],
    ];
    let steps: Vec<_> = sizes.iter().flat_map(|size| [80, 65, 50].map(|q| (*size, q))).collect();
    let (made, tries) = climb(&Recipe::realtime(0), usize::MAX);
    assert!(made == Err(Refused::OverLimit) && tries == steps);
    // The first one that fits is the answer, and nothing is tried after it.
    for fits in 1..=steps.len() {
        let (made, tries) = climb(&Recipe::realtime(0), fits);
        let (size, quality) = steps[fits - 1];
        assert!(made == Ok((vec![quality], size)) && tries == steps[..fits]);
    }
    let first = |recipe| climb(&recipe, usize::MAX).1;
    assert_eq!(
        first(Recipe::realtime(100))[..4],
        [85, 80, 65, 50].map(|q| ([100, 64], q))
    );
    assert_eq!(first(Recipe::CHAT), [85, 65, 45, 30].map(|q| ([127, 81], q)));
    assert_eq!(first(Recipe::CHAT_COMPACT), [65, 45, 30].map(|q| ([127, 81], q)));
    assert_eq!(first(Recipe::VOICE_TASK), [([127, 81], 60)]);
    // A failure of the encoder is not taken for a picture over the limit.
    let failed = first_that_fits(&full, &Recipe::CHAT, &go, &|_, _| Err(Refused::Codec));
    assert_eq!(failed, Err(Refused::Codec));
}

/// Wine stores the quality and then encodes at its own.
fn wine() -> bool {
    use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
    let ntdll: Vec<u16> = "ntdll.dll\0".encode_utf16().collect();
    // SAFETY: both names end with a zero, and the library is in every process.
    unsafe { GetProcAddress(GetModuleHandleW(ntdll.as_ptr()), c"wine_get_version".as_ptr().cast()).is_some() }
}

#[test]
fn the_encoder_is_told_the_quality() {
    let codec = wic::Codec::open().unwrap();
    for quality in [30, 45, 50, 60, 65, 80, 85] {
        assert_eq!(codec.chosen(quality).unwrap(), (f32::from(quality) / 100., 1));
    }
    assert_eq!(codec.chosen(255).unwrap().0, 1.);
}

#[test]
fn a_lower_quality_is_a_smaller_file() {
    if wine() {
        eprintln!("not checked: this encoder has one quality");
        return;
    }
    let size = [401, 301];
    let data = noise(size);
    let length = |qualities| {
        let recipe = Recipe {
            qualities,
            max_bytes: usize::MAX,
            ..Recipe::CHAT
        };
        encode(bgra(&data, size), &recipe, &go).unwrap().bytes().len()
    };
    let lengths = [length(&[85]), length(&[60]), length(&[30])];
    assert!(lengths.is_sorted_by(|a, b| a > b), "{lengths:?}");
}

#[test]
fn a_stop_ends_the_ladder_at_every_step() {
    let size = [301, 201];
    let data = noise(size);
    let asked = Cell::new(0);
    // No step fits, so the last question is before the last try.
    let recipe = Recipe {
        max_bytes: 10,
        ..Recipe::realtime(0)
    };
    let after = |most: u32, recipe: &Recipe| {
        asked.set(0);
        encode(bgra(&data, size), recipe, &|| {
            asked.set(asked.get() + 1);
            asked.get() > most
        })
        .err()
    };
    assert_eq!(after(u32::MAX, &recipe), Some(Refused::OverLimit));
    let steps = asked.get();
    // Once at the start, and for each of eight sizes once and before every quality.
    assert_eq!(steps, 1 + 8 * (1 + 3));
    for most in 0..steps {
        assert_eq!(after(most, &recipe), Some(Refused::Cancelled));
        assert_eq!(asked.get(), most + 1);
    }
    // Stopped while the picture that fits was made.
    assert_eq!(after(u32::MAX, &Recipe::VOICE_TASK), None);
    assert_eq!(asked.get(), 4);
    assert_eq!(after(3, &Recipe::VOICE_TASK), Some(Refused::Cancelled));
}

#[test]
fn a_wrong_size_is_refused_before_any_work() {
    let tried = |data: &[u8], size| encode(bgra(data, size), &Recipe::CHAT, &go).err();
    for size in [[8193, 1], [1, 8193], [u32::MAX, u32::MAX], [65536, 65536], [8192, 2049]] {
        assert_eq!(tried(&[0; 4], size), Some(Refused::TooBig), "{size:?}");
    }
    for (length, size) in [
        (0, [0, 0]),
        (0, [0, 5]),
        (0, [5, 0]),
        (15, [2, 2]),
        (17, [2, 2]),
        (12, [2, 2]),
        (0, [1, 1]),
    ] {
        assert_eq!(tried(&vec![0; length], size), Some(Refused::Unreadable), "{size:?}");
    }
}

#[test]
fn only_a_whole_plain_png_is_read() {
    let size = [40, 30];
    let good = png(size, png::ColorType::Rgba, &soft(size));
    let tried = |file: &[u8]| encode(Source::Png(file), &Recipe::CHAT, &go).err();
    assert_eq!(tried(&good), None);
    assert_eq!(tried(&vec![0; MAX_PNG + 1]), Some(Refused::TooBig));
    for bad in [
        &b""[..],
        b"not a picture",
        b"\xff\xd8\xff\xe0",
        &good[..good.len() / 2],
        &good[..good.len() - 1],
    ] {
        assert_eq!(tried(bad), Some(Refused::Unreadable));
    }
    let with = |at: usize, value: &[u8]| {
        let mut file = good.clone();
        file[at..at + value.len()].copy_from_slice(value);
        file
    };
    for bad in [
        // A huge size in the header, interlacing, a wrong checksum and broken pixels.
        with(16, &[0, 0, 0x7f, 0xff, 0, 0, 0x7f, 0xff]),
        with(16, &8193u32.to_be_bytes()),
        with(28, &[1]),
        with(29, &[0, 0, 0, 0]),
        with(60, &[0xaa; 8]),
        // The checksum after the last pixel.
        with(good.len() - 16, &[0; 4]),
        [&good[..], b"more"].concat(),
    ] {
        assert_eq!(tried(&bad), Some(Refused::Unreadable));
    }
    // Whole and interlaced, which is the same for one pixel.
    let mut one = png([1, 1], png::ColorType::Grayscale, &[7]);
    assert_eq!(tried(&one), None);
    one[28] = 1;
    one[29..33].copy_from_slice(&0x4d79abc3_u32.to_be_bytes());
    assert_eq!(tried(&one), Some(Refused::Unreadable));
    // Text in the file could be anything, so it is not a picture of this app.
    let mut text = Vec::new();
    let mut encoder = png::Encoder::new(&mut text, 1, 1);
    encoder.add_text_chunk("Title".into(), "a".into()).unwrap();
    encoder.write_header().unwrap().write_image_data(&[0]).unwrap();
    assert_eq!(tried(&text), Some(Refused::Unreadable));
}

fn apartment() -> Option<APTTYPE> {
    let (mut kind, mut more) = (APTTYPE::default(), APTTYPEQUALIFIER::default());
    // SAFETY: writes two numbers.
    unsafe { CoGetApartmentType(&mut kind, &mut more) }.ok().map(|()| kind)
}

#[test]
fn a_thread_keeps_the_com_it_had() {
    let size = [33, 17];
    let run = move || {
        let data = soft(size);
        encode(bgra(&data, size), &Recipe::VOICE_TASK, &go)
            .unwrap()
            .into_bytes()
    };
    for (mode, kind) in [
        (COINIT_APARTMENTTHREADED, APTTYPE_STA),
        (COINIT_MULTITHREADED, APTTYPE_MTA),
    ] {
        std::thread::spawn(move || {
            // SAFETY: first COM call of this thread, undone below.
            assert!(unsafe { CoInitializeEx(None, mode) }.is_ok());
            let kept = |found: Option<APTTYPE>| {
                // The first apartment of its kind in a process is its main one.
                found == Some(kind) || (kind == APTTYPE_STA && found == Some(APTTYPE_MAINSTA))
            };
            assert!(kept(apartment()));
            for _ in 0..3 {
                run();
                assert!(encode(bgra(&[], size), &Recipe::VOICE_TASK, &go).is_err());
            }
            assert!(kept(apartment()));
            // SAFETY: balances the call above.
            unsafe { CoUninitialize() };
        })
        .join()
        .unwrap();
    }
    // A thread without COM has none afterwards, so it can still become either kind.
    std::thread::spawn(move || {
        run();
        // SAFETY: both calls are balanced. The second mode would be refused
        // if the first call here had not been the only one.
        unsafe {
            assert_eq!(
                CoInitializeEx(None, COINIT_APARTMENTTHREADED),
                windows::Win32::Foundation::S_OK
            );
            CoUninitialize();
            assert_eq!(
                CoInitializeEx(None, COINIT_MULTITHREADED),
                windows::Win32::Foundation::S_OK
            );
            CoUninitialize();
        }
    })
    .join()
    .unwrap();
}

#[test]
fn pictures_can_be_made_at_the_same_time() {
    let size = [317, 211];
    let data = soft(size);
    let wanted = encode(bgra(&data, size), &Recipe::CHAT, &go).unwrap();
    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| {
                for _ in 0..5 {
                    let jpeg = encode(bgra(&data, size), &Recipe::CHAT, &go).unwrap();
                    assert!(jpeg.bytes() == wanted.bytes());
                }
            });
        }
    });
}

#[test]
fn only_the_pixels_around_a_point_are_compared() {
    // `[x, y]` is white, everything else black.
    let picture = |size: [u32; 2], white: Option<[u32; 2]>| {
        let mut file = Vec::new();
        let mut encoder = png::Encoder::new(&mut file, size[0], size[1]);
        encoder.set_color(png::ColorType::Rgb);
        let at = |n: u32| [n % size[0], n / size[0]];
        let rows: Vec<u8> = (0..size[0] * size[1])
            .flat_map(|n| [if Some(at(n)) == white { 255 } else { 0 }; 3])
            .collect();
        encoder.write_header().unwrap().write_image_data(&rows).unwrap();
        file
    };
    let plain = picture([40, 30], None);
    let same = |white: [u32; 2], at: [u32; 2]| same_around(&plain, &picture([40, 30], Some(white)), at, 4);
    for white in [[20, 10], [16, 6], [24, 14], [16, 14], [24, 6]] {
        assert!(!same(white, [20, 10]), "{white:?}");
    }
    for white in [[15, 10], [25, 10], [20, 5], [20, 15], [0, 0]] {
        assert!(same(white, [20, 10]), "{white:?}");
    }
    assert!(!same([0, 0], [2, 2]) && !same([39, 29], [39, 29]) && same([5, 0], [0, 0]));
    // Nothing to compare is no proof.
    assert!(!same_around(&plain, &picture([30, 40], None), [5, 5], 4));
    assert!(!same_around(&plain, &plain, [40, 5], 4) && !same_around(&plain, b"none", [5, 5], 4));
}
