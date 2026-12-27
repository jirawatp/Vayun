//! Offline OSSS v2 copy benchmark. Run as a single-threaded Rust test under
//! scripts/test_windows.py. The producer is a fixed in-memory byte array.
#[path = "../src-tauri/src/native_agent/desktop/region.rs"]
mod region;

use region::{latest, After, Mapping, Target};
use std::hint::black_box;
use std::time::Instant;

struct Fixture(Vec<u8>);

impl Mapping for Fixture {
    fn byte_len(&self) -> usize {
        self.0.len()
    }

    fn copy(&mut self, at: usize, bytes: &mut [u8]) -> bool {
        let Some(source) = self.0.get(at..).and_then(|s| s.get(..bytes.len())) else {
            return false;
        };
        bytes.copy_from_slice(source);
        true
    }

    fn pixels(&mut self, at: usize, len: usize, out: &mut Vec<u8>) -> Option<()> {
        out.extend_from_slice(self.0.get(at..)?.get(..len)?);
        Some(())
    }

    fn counter(&mut self, at: usize) -> Option<u64> {
        Some(u64::from_le_bytes(
            self.0.get(at..)?.get(..8)?.try_into().ok()?,
        ))
    }
}

fn measure(width: u32, height: u32) {
    // Fixed three-slot header. Sequence 5 uses slot 1 for the second time.
    let size = width as usize * height as usize * 4;
    let stride = size.div_ceil(16384) * 16384;
    let mut data = vec![0u8; 16384 + stride * 3];
    let words = [0x5353534f, 2, width, height, width * 4, 0x42475241, 3, 0];
    for (chunk, n) in data.chunks_exact_mut(4).zip(words) {
        chunk.copy_from_slice(&n.to_le_bytes());
    }
    for (offset, value) in [
        (32, 16384u64),
        (40, stride as u64),
        (80, 1f64.to_bits()),
        (88, 1f64.to_bits()),
        (96, 5),
        (104, 7),
        (112, 24 | (41 << 32)),
        (128, 8),
        (168, 1),
        (176, 970_000_000),
        (608, 4),
        (616, 5),
        (624, 960_000_000),
        (632, 990_000_000),
        (640, 980_000_000),
        (648, 960_000_000),
        (688, 1),
    ] {
        data[offset..offset + 8].copy_from_slice(&value.to_le_bytes());
    }
    for pos in [48, 136, 656] {
        for (chunk, n) in
            data[pos..]
                .chunks_exact_mut(8)
                .zip([16f64, 32., width as f64, height as f64])
        {
            chunk.copy_from_slice(&n.to_le_bytes());
        }
    }
    data[16384 + stride..16384 + stride + size].fill(17);
    let mut map = Fixture(data);
    let target = Target {
        helper_pid: 24,
        hwnd: 41,
        x: 16,
        y: 32,
        width,
        height,
        slots: 3,
    };
    let mut previous = None;
    let mut samples = [0u128; 101];
    for (index, sample) in samples.iter_mut().enumerate() {
        // Simulate writer progress by one ring revolution between pulls.
        let i = index as u64;
        let seq = 5 + 3 * i;
        let capture = 960_000_000 + i;
        for (offset, n) in [
            (96, seq),
            (104, seq + 2),
            (608, 4 + 2 * i),
            (616, seq),
            (624, capture),
            (648, capture),
        ] {
            map.0[offset..offset + 8].copy_from_slice(&n.to_le_bytes());
        }
        let after = After {
            sequence: seq - 1,
            time_ns: capture - 1,
        };
        let start = Instant::now();
        let frame = black_box(
            latest(black_box(&mut map), target, after, previous.take(), || {
                1_000_000_000
            })
            .unwrap(),
        );
        *sample = start.elapsed().as_nanos();
        assert_eq!(
            (frame.sequence, frame.captured_ns, frame.bgra.len()),
            (seq, capture, size)
        );
        assert_eq!((frame.bgra[0], frame.bgra[size - 1]), (17, 17));
        previous = Some(frame);
    }
    println!("REGION {width} {height} {samples:?}");
}

#[test]
fn measure_synthetic_region() {
    measure(640, 360);
    measure(1280, 720);
}
