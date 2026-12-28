//! Windows OSSS v2 region frames, written by `desktop_driver::stream` or by
//! ScreenStream.cs (H and Slots). Only the exact tracked window at physical
//! pixel scale. No mapping or capture here.
//! The owner must separately enforce consent, cancellation, helper lifetime,
//! window ownership, focus and occlusion. WinOnScreen alone cannot prove them.

// The standalone replay benchmark has no Cargo dependencies. Only 64-bit
// Windows supports the adapter's aligned, read-only sequence loads.
#[cfg(all(windows, feature = "native-drive", target_pointer_width = "64"))]
#[path = "region/windows.rs"]
pub(crate) mod windows;

// Also used by the writer.
pub(crate) const PAGE: usize = 16_384;
pub(crate) const TABLE: usize = 512;
pub(crate) const META: usize = 96;
pub(crate) const LATEST: usize = 96;
pub(crate) const WINDOW: usize = 128;
const MAX_FRAME: usize = 32 * 1024 * 1024;
const MAX_MAPPING: usize = 128 * 1024 * 1024;
const MAX_AGE_NS: u64 = 250_000_000;
const WINDOW_AGE_NS: u64 = 100_000_000; // TrackWindow samples every 50 ms.
const DELIVERY_NS: u64 = 16_666_667; // area_stream.py rounds arrival back one frame.

/// Copy into owned storage. A live adapter must never borrow the producer's
/// mutable pages as a Rust slice. Keep one mapping pinned, check every range,
/// and return failure on a short copy, lost producer or revoked access.
pub(crate) trait Mapping {
    fn byte_len(&self) -> usize;
    fn copy(&mut self, offset: usize, out: &mut [u8]) -> bool;
    /// Append exactly one copy to an empty, preallocated buffer.
    fn pixels(&mut self, offset: usize, len: usize, out: &mut Vec<u8>) -> Option<()>;
    /// One aligned, indivisible little-endian load. The adapter must order
    /// preceding and following copies across each sequence lock observation.
    fn counter(&mut self, offset: usize) -> Option<u64>;
}

/// From the owned helper process and approved target, never the shared header.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Target {
    pub helper_pid: u32,
    pub hwnd: u32,
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    pub slots: u32,
}

#[derive(Clone, Copy)]
pub(crate) struct After {
    pub sequence: u64,
    /// Strict lower bound in QPC nanoseconds, including any intervening input.
    pub time_ns: u64,
}

pub(crate) struct Frame {
    target: Target,
    pub sequence: u64,
    pub captured_ns: u64,
    pub bgra: Vec<u8>,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Error {
    Unavailable,
    Layout,
    TargetChanged,
    Unstable,
    Stale,
}

use Error::*;

fn read<const N: usize>(map: &mut impl Mapping, at: usize) -> Result<[u8; N], Error> {
    let mut bytes = [0; N];
    map.copy(at, &mut bytes).then_some(bytes).ok_or(Unavailable)
}

// Offsets below are constants in our local, fixed-size header/metadata copies.
fn word(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap())
}

fn wide(bytes: &[u8], at: usize) -> u64 {
    u64::from_le_bytes(bytes[at..at + 8].try_into().unwrap())
}

impl Target {
    fn matches(&self, bytes: &[u8], at: usize) -> bool {
        let rect = [self.x as f64, self.y as f64, self.width as f64, self.height as f64];
        rect.iter()
            .enumerate()
            .all(|(i, v)| wide(bytes, at + i * 8) == v.to_bits())
    }

    /// Derive all offsets independently of what the producer advertises: the
    /// bytes of one frame, from one slot to the next, and of the whole mapping.
    pub(crate) fn bounds(&self) -> Result<(usize, usize, usize), Error> {
        if self.helper_pid == 0
            || self.hwnd == 0
            || !(2..=8).contains(&self.slots)
            || !(1..=8192).contains(&self.width)
            || !(1..=8192).contains(&self.height)
            || self.x.checked_add_unsigned(self.width).is_none()
            || self.y.checked_add_unsigned(self.height).is_none()
        {
            return Err(Layout);
        }
        // Even on 32-bit targets the dimension bound limits this to 256 MiB.
        let size = self.width as usize * self.height as usize * 4;
        let stride = size.div_ceil(PAGE) * PAGE;
        let length = PAGE + stride * self.slots as usize;
        if size > MAX_FRAME || length > MAX_MAPPING {
            return Err(Layout);
        }
        Ok((size, stride, length))
    }

    fn layout(&self, map: &mut impl Mapping) -> Result<(usize, usize), Error> {
        let (size, stride, length) = self.bounds()?;
        if map.byte_len() != length {
            return Err(Layout);
        }
        let h = read::<124>(map, 0)?;
        if word(&h, 0) != 0x5353_534f
            || word(&h, 4) != 2
            || word(&h, 8) != self.width
            || word(&h, 12) != self.height
            || word(&h, 16) != self.width * 4
            || word(&h, 20) != 0x4247_5241 // FourCCBGRA
            || word(&h, 24) != self.slots
            || word(&h, 28) != 0
            || wide(&h, 32) != PAGE as u64
            || wide(&h, 40) != stride as u64
            || word(&h, 120) != 0
        // region
        {
            return Err(Layout);
        }
        if !self.matches(&h, 48)
            || wide(&h, 80) != 1f64.to_bits()
            || wide(&h, 88) != 1f64.to_bits()
            || word(&h, 112) != self.helper_pid
            || word(&h, 116) != self.hwnd
        {
            return Err(TargetChanged);
        }
        Ok((size, stride))
    }
}

/// One attempt, one bounded owned pixel buffer, no retry loop. A newer
/// publication during the copy invalidates this attempt. Callers must use a
/// bounded deadline and recheck permissions before another attempt.
pub(crate) fn latest(
    map: &mut impl Mapping,
    target: Target,
    after: After,
    previous: Option<Frame>,
    now_ns: impl FnOnce() -> u64,
) -> Result<Frame, Error> {
    let (size, stride) = target.layout(map)?;
    // Consume the earlier frame within one approved read. Never make an
    // older image available after a failed, partial or interrupted copy.
    if let Some(frame) = &previous {
        if frame.target != target {
            return Err(TargetChanged);
        }
        if frame.sequence > after.sequence || frame.captured_ns > after.time_ns {
            return Err(Stale);
        }
    }
    let sequence = map.counter(LATEST).ok_or(Unavailable)?;
    if sequence <= after.sequence || sequence > i64::MAX as u64 {
        return Err(Stale);
    }
    let slots = u64::from(target.slots);
    let slot = ((sequence - 1) % slots) as usize;
    let meta = TABLE + slot * META;
    // Each use advances this slot's generation by two, starting at zero.
    let generation = 2 * ((sequence - 1) / slots + 1);
    let window = map.counter(WINDOW).ok_or(Unavailable)?;
    if window == 0 || window & 1 != 0 || map.counter(meta).ok_or(Unavailable)? != generation {
        return Err(Unstable);
    }
    let live = read::<56>(map, WINDOW)?;
    let frame = read::<META>(map, meta)?;
    if wide(&live, 0) != window || wide(&frame, 0) != generation || wide(&frame, 8) != sequence {
        return Err(Unstable);
    }
    if wide(&live, 40) != 1 || wide(&frame, 80) != 1 || !target.matches(&live, 8) || !target.matches(&frame, 48) {
        return Err(TargetChanged);
    }
    let capture = wide(&frame, 16);
    let publish = wide(&frame, 24);
    let arrival = wide(&frame, 32);
    let checked = wide(&live, 48);
    let captured_ns = capture.min(arrival.saturating_sub(DELIVERY_NS));
    if capture != wide(&frame, 40)
        || capture > arrival
        || arrival > publish
        || checked <= after.time_ns
        || captured_ns <= after.time_ns
    {
        return Err(Stale);
    }

    let mut bgra = previous.map(|f| f.bgra).unwrap_or_default();
    bgra.clear();
    bgra.try_reserve_exact(size).map_err(|_| Unavailable)?;
    map.pixels(PAGE + slot * stride, size, &mut bgra).ok_or(Unavailable)?;
    if bgra.len() != size {
        return Err(Unavailable);
    }
    target.layout(map)?;
    if map.counter(meta).ok_or(Unavailable)? != generation
        || map.counter(WINDOW).ok_or(Unavailable)? != window
        || map.counter(LATEST).ok_or(Unavailable)? != sequence
    {
        return Err(Unstable);
    }
    let now = now_ns();
    if publish > now || checked > now || now - captured_ns > MAX_AGE_NS || now - checked > WINDOW_AGE_NS {
        return Err(Stale);
    }
    Ok(Frame {
        target,
        sequence,
        captured_ns,
        bgra,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const TARGET: Target = Target {
        helper_pid: 24,
        hwnd: 41,
        x: -1024,
        y: 32,
        width: 91,
        height: 51,
        slots: 3,
    };
    const AFTER: After = After {
        sequence: 4,
        time_ns: 900_000_000,
    };
    const NOW: u64 = 1_000_000_000;
    // Sequence 5 is the second use of slot 1. A 91x51 image spans two pages.
    const ACTIVE: usize = 608;
    const PIXELS: usize = 49_152;
    const BYTES: usize = 18_564;

    #[cfg(all(windows, feature = "native-drive", target_pointer_width = "64"))]
    pub(super) fn windows_fixture() -> (Target, After, u64, Vec<u8>) {
        let mut fixture = Fixture::new();
        let target = Target {
            helper_pid: std::process::id(),
            ..TARGET
        };
        fixture.data[112..116].copy_from_slice(&target.helper_pid.to_le_bytes());
        (target, AFTER, NOW, fixture.data)
    }

    struct Fixture {
        data: Vec<u8>,
        change: Option<(usize, u64)>,
        pixels_read: usize,
        short_copy: bool,
    }

    impl Fixture {
        fn put(&mut self, at: usize, value: u64) {
            self.data[at..at + 8].copy_from_slice(&value.to_le_bytes());
        }

        fn new() -> Self {
            let mut f = Self {
                data: vec![0; 114_688],
                change: None,
                pixels_read: 0,
                short_copy: false,
            };
            for (i, n) in [0x5353_534fu32, 2, 91, 51, 364, 0x4247_5241, 3, 0]
                .into_iter()
                .enumerate()
            {
                f.data[i * 4..i * 4 + 4].copy_from_slice(&n.to_le_bytes());
            }
            f.put(32, 16_384);
            f.put(40, 32_768);
            for offset in [48, 136, ACTIVE + 48] {
                for (i, n) in [-1024f64, 32., 91., 51.].into_iter().enumerate() {
                    f.put(offset + i * 8, n.to_bits());
                }
            }
            f.put(80, 1f64.to_bits());
            f.put(88, 1f64.to_bits());
            f.put(96, 5);
            f.put(104, 7);
            f.put(112, 24 | (41 << 32));
            f.put(128, 8);
            f.put(168, 1);
            f.put(176, 970_000_000);
            f.put(ACTIVE, 4);
            f.put(ACTIVE + 8, 5);
            f.put(ACTIVE + 16, 960_000_000);
            f.put(ACTIVE + 24, 990_000_000);
            f.put(ACTIVE + 32, 980_000_000);
            f.put(ACTIVE + 40, 960_000_000);
            f.put(ACTIVE + 80, 1);
            f.data[PIXELS..PIXELS + BYTES].fill(17);
            f
        }

        fn reject(&mut self, why: Error) {
            assert_eq!(latest(self, TARGET, AFTER, None, || NOW).err(), Some(why));
        }
    }

    impl Mapping for Fixture {
        fn byte_len(&self) -> usize {
            self.data.len()
        }

        fn copy(&mut self, offset: usize, out: &mut [u8]) -> bool {
            out.copy_from_slice(&self.data[offset..offset + out.len()]);
            true
        }

        fn pixels(&mut self, offset: usize, len: usize, out: &mut Vec<u8>) -> Option<()> {
            out.extend_from_slice(self.data.get(offset..)?.get(..len - usize::from(self.short_copy))?);
            self.pixels_read += len;
            if let Some((at, n)) = self.change.take() {
                self.put(at, n);
            }
            Some(())
        }

        fn counter(&mut self, offset: usize) -> Option<u64> {
            assert_eq!(offset % 8, 0);
            Some(wide(&self.data, offset))
        }
    }

    #[test]
    fn recycles_only_a_consumed_frame_from_the_same_target_and_discards_failed_copies() {
        for short in [false, true] {
            let mut map = Fixture::new();
            let first = latest(&mut map, TARGET, AFTER, None, || NOW).unwrap();
            let address = first.bgra.as_ptr();
            let after = After {
                sequence: first.sequence,
                time_ns: first.captured_ns,
            };
            map.put(96, 8);
            map.put(104, 9);
            map.put(ACTIVE, 6);
            map.put(ACTIVE + 8, 8);
            map.put(ACTIVE + 16, 961_000_000);
            map.put(ACTIVE + 40, 961_000_000);
            map.data[PIXELS..PIXELS + BYTES].fill(91);
            map.short_copy = short;
            let next = latest(&mut map, TARGET, after, Some(first), || NOW);
            if short {
                assert_eq!(next.err(), Some(Unavailable));
            } else {
                let frame = next.unwrap();
                assert_eq!(frame.bgra.as_ptr(), address);
                assert!(frame.bgra.iter().all(|v| *v == 91));
                let changed = Target { hwnd: 19, ..TARGET };
                map.put(112, 24 | (19 << 32));
                assert_eq!(
                    latest(&mut map, changed, after, Some(frame), || NOW).err(),
                    Some(TargetChanged)
                );
            }
        }
    }

    #[test]
    fn never_returns_a_short_pixel_copy() {
        let mut map = Fixture::new();
        map.short_copy = true;
        map.reject(Unavailable);
    }

    #[test]
    fn copies_only_active_pixels_after_wrap_without_padding() {
        let mut f = Fixture::new();
        let frame = latest(&mut f, TARGET, AFTER, None, || NOW).unwrap();
        assert_eq!(frame.sequence, 5);
        assert_eq!(frame.captured_ns, 960_000_000);
        assert_eq!(frame.bgra.len(), BYTES);
        assert_eq!(f.pixels_read, BYTES);
        f.data.fill(0);
        assert!(frame.bgra.iter().all(|&v| v == 17));
    }

    #[test]
    fn rejects_untrusted_header_or_truncated_last_slot_before_pixel_copy() {
        for i in [0, 4, 8, 12, 16, 20, 24, 28, 32, 39, 40, 47, 120] {
            let mut f = Fixture::new();
            f.data[i] ^= 1;
            f.reject(Layout);
            assert_eq!(f.pixels_read, 0);
        }
        let mut f = Fixture::new();
        f.data.pop();
        f.reject(Layout);
        assert_eq!(f.pixels_read, 0);
    }

    #[test]
    fn rejects_limits_and_coordinate_overflow() {
        let mut f = Fixture::new();
        for target in [
            Target { slots: 1, ..TARGET },
            Target { slots: 9, ..TARGET },
            Target { x: i32::MAX, ..TARGET },
            Target { y: i32::MAX, ..TARGET },
            Target { width: 0, ..TARGET },
            Target {
                width: u32::MAX,
                ..TARGET
            },
            Target {
                width: 8192,
                height: 8192,
                ..TARGET
            },
            Target {
                width: 4096,
                height: 2048,
                slots: 8,
                ..TARGET
            },
            Target {
                helper_pid: 0,
                ..TARGET
            },
            Target { hwnd: 0, ..TARGET },
        ] {
            assert_eq!(latest(&mut f, target, AFTER, None, || NOW).err(), Some(Layout));
        }
        assert_eq!(f.pixels_read, 0);
    }

    #[test]
    fn refuses_changed_window_helper_scale_or_visibility() {
        for i in [
            48,
            56,
            64,
            72,
            80,
            88,
            112,
            116,
            136,
            160,
            168,
            ACTIVE + 56,
            ACTIVE + 80,
        ] {
            let mut f = Fixture::new();
            f.data[i] ^= 1;
            f.reject(TargetChanged);
            assert_eq!(f.pixels_read, 0);
        }
        let mut f = Fixture::new();
        f.put(ACTIVE + 48, f64::NAN.to_bits());
        f.reject(TargetChanged);
    }

    #[test]
    fn refuses_odd_or_mismatched_generations_before_copy() {
        for (at, value) in [(128, 0), (128, 7), (ACTIVE, 3), (ACTIVE, 2), (ACTIVE + 8, 2)] {
            let mut f = Fixture::new();
            f.put(at, value);
            f.reject(Unstable);
            assert_eq!(f.pixels_read, 0);
        }
    }

    #[test]
    fn drops_torn_superseded_or_rebound_frames_during_copy() {
        for change in [(ACTIVE, 5), (ACTIVE, 6), (128, 10), (96, 6)] {
            let mut f = Fixture::new();
            f.change = Some(change);
            f.reject(Unstable);
            assert_eq!(f.pixels_read, BYTES);
        }
        let mut f = Fixture::new();
        f.change = Some((112, 55 | (41 << 32)));
        f.reject(TargetChanged);
    }

    #[test]
    fn requires_new_sequence_and_conservative_post_input_time() {
        for sequence in [0, 4, u64::MAX] {
            let mut f = Fixture::new();
            f.put(96, sequence);
            f.reject(Stale);
        }
        let mut f = Fixture::new();
        let after = After {
            time_ns: 960_000_000,
            ..AFTER
        };
        assert_eq!(latest(&mut f, TARGET, after, None, || NOW).err(), Some(Stale));
        f.put(ACTIVE + 16, 978_000_000);
        f.put(ACTIVE + 40, 978_000_000);
        let frame = latest(&mut f, TARGET, AFTER, None, || NOW).unwrap();
        assert_eq!(frame.captured_ns, 963_333_333);
        let after = After {
            time_ns: frame.captured_ns,
            ..AFTER
        };
        assert_eq!(latest(&mut f, TARGET, after, None, || NOW).err(), Some(Stale));
    }

    #[test]
    fn rejects_out_of_order_future_and_expired_times_after_copy() {
        for (at, time) in [
            (ACTIVE + 16, 0),
            (ACTIVE + 32, 950_000_000),
            (ACTIVE + 24, 970_000_000),
            (ACTIVE + 24, NOW + 1),
            (176, NOW + 1),
            (176, AFTER.time_ns),
        ] {
            let mut f = Fixture::new();
            f.put(at, time);
            f.reject(Stale);
        }
        let mut f = Fixture::new();
        assert_eq!(
            latest(&mut f, TARGET, AFTER, None, || NOW + 71_000_000).err(),
            Some(Stale)
        );
        f.put(176, NOW + 220_000_000);
        assert_eq!(
            latest(&mut f, TARGET, AFTER, None, || NOW + 220_000_000).err(),
            Some(Stale)
        );
    }
}
