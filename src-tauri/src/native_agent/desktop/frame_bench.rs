//! Offline fixture replay. No capture, driver, image upload, model or input.
use super::protocol::Image;
use base64::{engine::general_purpose::STANDARD, Engine};
use serde_json::{json, Value};
use std::hint::black_box;
use std::time::Instant;

fn sample_fixture(name: &str, id: usize) -> Value {
    let bytes = std::fs::read(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../assets/appearance")
            .join(name),
    )
    .unwrap();
    json!({"kind":"capture","binding":{"surface":"test"},
        "image":{"id":format!("frame-{id}"),"kind":"window","scope":"test","width":1040,"height":1180,"png":STANDARD.encode(bytes)},
        "coordinates":{"space":"window-pixels","nativeSpace":"screen-pixels","origin":"top-left","toNative":[1,0,0,1,0,0]}})
}

#[test]
#[ignore = "manual offline comparison of the validated frame path"]
fn measure_local_frame_processing() {
    let target = json!({"surface":"test"});
    let first = sample_fixture("setup-model.png", 1);
    let second = sample_fixture("setup-custom.png", 2);
    let third = sample_fixture("setup-custom.png", 3);
    let cold = Instant::now();
    let expected = Image::decode(third.clone(), &target).unwrap();
    let byte_count = STANDARD.decode(&expected.1).unwrap().len();
    println!("fixture cold_us={} bytes={byte_count}", cold.elapsed().as_micros());
    let replay = |cache: bool| {
        let mut sent = 0;
        let mut decoded = 0;
        let mut previous: Option<Image> = None;
        for value in [&first, &second, &third] {
            let (image, png) = Image::decode(value.clone(), &target).unwrap();
            sent += png.len();
            // The previous implementation reused OCR after an identical, separately
            // approved read. Preserve that saving in the matched reference.
            if !cache || !previous.as_ref().is_some_and(|old| image.matches(old)) {
                decoded += black_box(STANDARD.decode(&png).unwrap()).len();
            }
            previous = Some(black_box(image));
        }
        (sent, decoded)
    };
    let time = |name: &str, run: &dyn Fn() -> (usize, usize)| {
        let mut samples = Vec::with_capacity(51);
        let mut counts = None;
        for _ in 0..51 {
            let begin = Instant::now();
            let result = black_box(run());
            samples.push(begin.elapsed().as_micros());
            assert_eq!(*counts.get_or_insert(result), result);
        }
        samples.sort_unstable();
        let (sent, decoded) = counts.unwrap();
        println!(
            "{name} median_us={} p95_us={} encoded_bytes={sent} ocr_input_bytes={decoded}",
            samples[25], samples[48]
        );
    };
    time("uncached_snapshots", &|| replay(false));
    time("cached_snapshots", &|| replay(true));
    time("single_image", &|| {
        let (img, png) = Image::decode(third.clone(), &target).unwrap();
        black_box(img);
        (png.len(), 0)
    });
    time("single_read", &|| {
        let frame = super::stream::sample(false, || Image::unpack(third.clone(), &target), || Ok(()))
            .unwrap()
            .frame;
        black_box(frame.image);
        (frame.png.len(), 0)
    });
    let stream = || {
        let mut packets = [&first, &second, &third].into_iter();
        let frame = super::stream::replay(|| Image::unpack(packets.next().unwrap().clone(), &target))
            .unwrap()
            .frame;
        assert!(packets.next().is_none());
        assert!(expected.0.matches(&frame.image));
        assert_eq!(frame.png, expected.1);
        assert_eq!(frame.bytes.len(), byte_count);
        (frame.png.len(), black_box(&frame.bytes).len())
    };
    time("stream", &stream);
}
