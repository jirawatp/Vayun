//! Offline window pixels and OCR only.
use super::*;

const WIDTH: usize = 400;
const HEIGHT: usize = 320;
const AREA: Rect = [64, 96, 304, 288];
const BUTTON: Rect = [96, 128, 124, 156];
const POINT: [i32; 2] = [110, 142];
const NEXT: Rect = [192, 160, 220, 188];
const BLUE: [u8; 3] = [47, 107, 255];
type Ocr = (String, [u32; 4]);

fn fill(pixels: &mut [u8], [l, t, r, b]: Rect, colour: [u8; 3]) {
    for y in t..b {
        for x in l..r {
            let i = 3 * (y as usize * WIDTH + x as usize);
            pixels[i..i + 3].copy_from_slice(&colour);
        }
    }
}

fn picture(rect: Rect) -> Vec<u8> {
    let mut pixels = vec![15; WIDTH * HEIGHT * 3];
    fill(&mut pixels, rect, BLUE);
    pixels
}

fn rgb(pixels: &[u8]) -> Rgb<'_> {
    Rgb::new(WIDTH, HEIGHT, pixels).unwrap()
}

fn lines() -> [Ocr; 3] {
    [
        ("Save  5".into(), [96, 128, 28, 28]),
        ("Item A".into(), [152, 128, 56, 20]),
        ("Score 12".into(), [8, 220, 48, 20]),
    ]
}

#[test]
fn hold_the_original_control_label_context_pixels_and_size() {
    let pixels = picture(BUTTON);
    let new = || Reference::new(rgb(&pixels), POINT, None, &lines(), 1.0).unwrap();
    let mut reference = new();
    assert_eq!(reference.text(), Some("save 5"));
    let mut same = lines();
    same[0].0 = " SAVE 5 ".into();
    same[2].0 = "Score ๙๙".into();
    assert!(reference.matches(rgb(&pixels), [115, 144], &same));
    for (index, label) in [(0, "Save 6"), (1, "Item B"), (2, "Confirm")] {
        let mut changed = lines();
        changed[index].0 = label.into();
        assert!(!new().matches(rgb(&pixels), POINT, &changed));
    }
    let mut changed = pixels.clone();
    fill(&mut changed, BUTTON, [255, 120, 15]);
    assert!(!new().matches(rgb(&changed), POINT, &lines()));
    assert!(!new().matches(rgb(&pixels), [124, 140], &lines()));
    let resized = Rgb::new(WIDTH, HEIGHT - 1, &pixels[..3 * WIDTH * (HEIGHT - 1)]).unwrap();
    assert!(!reference.matches(resized, POINT, &lines()));
    assert!(
        !reference.matches(rgb(&pixels), POINT, &lines()),
        "a failed guard stays closed"
    );
}

#[test]
fn an_icon_still_requires_window_text_and_a_safe_caption_margin() {
    let pixels = picture(BUTTON);
    let frame = rgb(&pixels);
    let words = &lines()[2..];
    assert!(Reference::new(frame, POINT, None, &[], 1.0).is_none());
    let mut icon = Reference::new(frame, POINT, None, words, 1.0).unwrap();
    assert_eq!(icon.text(), None);
    assert!(icon.matches(frame, [111, 141], words));
    assert!(
        !icon.matches(frame, [128, 142], words),
        "too little overlap"
    );
    for scale in [0.0, -1.0, f64::NAN, f64::INFINITY] {
        assert!(Reference::new(frame, POINT, None, words, scale).is_none());
    }
    for point in [[-1, 40], [400, 60], [30, 320], [300, 85], [399, 0]] {
        assert!(Reference::new(frame, point, None, words, 1.0).is_none());
    }
    assert!(Reference::new(frame, [300, 85], None, words, 2.0).is_some());
}

#[test]
fn malformed_ocr_and_oversized_frames_are_never_truncated() {
    let pixels = picture(BUTTON);
    for bad in [
        ("".into(), [0, 0, 1, 1]),
        ("a".repeat(32769), [0, 0, 1, 1]),
        ("other".into(), [10, 10, 0, 8]),
        ("other".into(), [398, 10, 3, 8]),
        ("other".into(), [u32::MAX, 10, 10, 8]),
    ] {
        let mut items = lines().to_vec();
        items.push(bad);
        assert!(Reference::new(rgb(&pixels), POINT, None, &items, 1.0).is_none());
    }
    let too_many = vec![lines()[0].clone(); 257];
    assert!(Reference::new(rgb(&pixels), POINT, None, &too_many, 1.0).is_none());
    let wide = Rgb::new(1600, 80, &pixels).unwrap();
    assert!(Reference::new(wide, [110, 40], None, &lines()[1..], 1.0).is_none());
}

#[test]
fn region_follows_only_the_agreed_unlabelled_block_and_stops_after_three_stuck_clicks() {
    let pixels = picture(BUTTON);
    let next = picture(NEXT);
    let mut reference = Reference::new(rgb(&pixels), POINT, Some(AREA), &[], 1.0).unwrap();
    assert_eq!(reference.text(), None);
    assert!(reference.matches(rgb(&pixels), POINT, &[]));
    assert!(reference.matches(rgb(&pixels), POINT, &[]));
    for _ in 0..3 {
        assert!(reference.matches(rgb(&next), [208, 170], &[]));
    }
    assert!(!reference.matches(rgb(&next), [208, 170], &[]));
    assert!(!reference.matches(rgb(&pixels), POINT, &[]));
}

#[test]
fn region_rejects_a_changed_block_new_text_covers_and_changes_elsewhere() {
    let pixels = picture(BUTTON);
    let new = || Reference::new(rgb(&pixels), POINT, Some(AREA), &[], 1.0).unwrap();
    let mut other = pixels.clone();
    fill(&mut other, BUTTON, [255, 55, 20]);
    assert!(!new().matches(rgb(&other), POINT, &[]));
    assert!(!new().matches(rgb(&picture([96, 128, 145, 156])), POINT, &[]));
    assert!(!new().matches(rgb(&pixels), POINT, &[("Buy".into(), [230, 160, 20, 10])]));
    assert!(!new().matches(rgb(&pixels), POINT, &[("1".into(), [96, 128, 8, 10])]));
    for patch in [[0, 0, 400, 80], [130, 96, 304, 280]] {
        let mut covered = pixels.clone();
        fill(&mut covered, patch, [255; 3]);
        assert!(!new().matches(rgb(&covered), POINT, &[]));
    }
    assert!(!new().matches(rgb(&pixels), [i32::MAX, i32::MIN], &[]));
}

#[test]
fn region_respects_edges_caption_buttons_area_and_minimum_model_size() {
    let pixels = picture(BUTTON);
    for bad in [
        [70, 104, 150, 260],
        [64, 20, 304, 220],
        [0, 75, 400, 260],
        [0, 70, 360, 300],
        [64, 96, i32::MAX, 280],
        [64, 128, 12, 280],
    ] {
        assert!(Reference::new(rgb(&pixels), POINT, Some(bad), &[], 1.0).is_none());
    }
    assert!(Reference::new(rgb(&pixels), POINT, Some(AREA), &lines(), 1.0).is_none());
    let small = picture([96, 128, 111, 144]);
    assert!(Reference::new(rgb(&small), POINT, Some(AREA), &[], 1.0).is_none());
    let edge = picture([64, 128, 92, 156]);
    assert!(Reference::new(rgb(&edge), [67, 142], Some(AREA), &[], 1.0).is_none());
    let mut allowed = Reference::new(rgb(&edge), [68, 142], Some(AREA), &[], 1.0).unwrap();
    assert!(!allowed.matches(rgb(&edge), [67, 142], &[]));
}
