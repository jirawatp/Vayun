//! JPEG pictures of an approved window, for a model that runs elsewhere and
//! for the one picture a spoken sentence may take along. It ports the Pillow
//! steps of screenshot_budget.py, live_brain.py and voice_screen.py. Rust
//! reads and scales the pixels and Windows encodes them. Nothing here
//! captures, sends, stores or logs a picture, or decides that one may leave.
mod jfif;
mod pixels;
mod scale;
#[cfg(test)]
mod tests;
mod wic;

use ring::digest::{digest, SHA256};

/// The limits of `decision::valid_png`, for raw pixels too.
const MAX_SIDE: u32 = 8192;
const MAX_PIXELS: u32 = 16 * 1024 * 1024;
const MAX_PNG: usize = 16 * 1024 * 1024;

type Result<T> = std::result::Result<T, Refused>;

/// Why there is no picture. It never says what was in it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Refused {
    /// The caller stopped it, perhaps just after the last step.
    Cancelled,
    /// More sides, pixels or bytes than any window has.
    TooBig,
    /// Not a PNG of this app, or pixels that do not match their size.
    Unreadable,
    /// No step of the recipe fits its limit.
    OverLimit,
    /// Windows could not encode it.
    Codec,
}

/// Which byte of a pixel is which. The fourth one is alpha.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Order {
    Bgra,
    Rgba,
}

pub(crate) enum Source<'a> {
    /// The file, not its base64.
    Png(&'a [u8]),
    /// Rows from the top, with nothing between them.
    Pixels {
        data: &'a [u8],
        width: u32,
        height: u32,
        order: Order,
    },
}

/// What becomes of alpha. Pillow's `convert("RGB")` leaves it out, and
/// screenshot_budget.py lays the picture on white first.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Alpha {
    /// The right one for pixels straight from GDI, whose alpha is often 0.
    Ignore,
    OnWhite,
}

/// The largest first size. A picture is never enlarged.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Fit {
    Same,
    /// At most this many pixels on the longer side.
    Longest(u32),
    /// Inside this width and height.
    Within(u32, u32),
}

/// The tries, in order: every quality at the first size, then every quality
/// at three quarters of it, and so on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Recipe {
    pub(crate) fit: Fit,
    pub(crate) filter: scale::Filter,
    pub(crate) alpha: Alpha,
    pub(crate) qualities: &'static [u8],
    /// How many sizes to try, the first one included.
    pub(crate) sizes: u8,
    /// JPEG bytes. Python also sends a PNG of at most this size as it is to a
    /// task model. That choice is the caller's.
    pub(crate) max_bytes: usize,
}

/// The most bytes whose base64 has at most this many characters.
const fn in_base64(chars: usize) -> usize {
    chars / 4 * 3
}

const DATA_URL: usize = "data:image/jpeg;base64,".len();

impl Recipe {
    /// voice_screen.py: the running task's window, with a sentence.
    pub(crate) const VOICE_TASK: Self = Self {
        fit: Fit::Within(640, 360),
        filter: scale::Filter::Bicubic,
        alpha: Alpha::Ignore,
        qualities: &[60],
        sizes: 1,
        max_bytes: 192 * 1024,
    };
    /// voice_screen.py: the whole screen while no task runs. Smaller than
    /// this, the voice models made up small text.
    pub(crate) const VOICE_SCREEN: Self = Self {
        fit: Fit::Within(960, 540),
        ..Self::VOICE_TASK
    };
    /// screenshot_budget.py: chat models. The size stays, as their points
    /// are the driver's pixels.
    pub(crate) const CHAT: Self = Self {
        fit: Fit::Same,
        filter: scale::Filter::Lanczos,
        alpha: Alpha::OnWhite,
        qualities: &[85, 65, 45, 30],
        sizes: 1,
        max_bytes: in_base64(768 * 1024 - DATA_URL),
    };
    /// The same after the server refused a request as too large.
    pub(crate) const CHAT_COMPACT: Self = Self {
        qualities: &[65, 45, 30],
        max_bytes: in_base64(192 * 1024 - DATA_URL),
        ..Self::CHAT
    };

    /// live_brain.py: realtime task models, whose server hangs up on a larger
    /// picture. `longest` is VAYUN_BRAIN_PICTURE_MAX, and 0 keeps the size.
    pub(crate) const fn realtime(longest: u32) -> Self {
        Self {
            fit: if longest == 0 { Fit::Same } else { Fit::Longest(longest) },
            filter: scale::Filter::Lanczos,
            alpha: Alpha::Ignore,
            qualities: if longest == 0 { &[80, 65, 50] } else { &[85, 80, 65, 50] },
            sizes: 8,
            max_bytes: in_base64(200_000),
        }
    }
}

/// Where a pixel of the sent picture is in the window's picture and back. The
/// two sizes are the exact scale factors. All steps are in whole numbers, so
/// a point does not move with the size of the picture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Map {
    pub(crate) source: [u32; 2],
    pub(crate) sent: [u32; 2],
}

impl Map {
    /// The window's pixel under the middle of a sent pixel. None outside the picture.
    pub(crate) fn to_source(self, point: [u32; 2]) -> Option<[u32; 2]> {
        middle(point, self.sent, self.source)
    }

    /// The sent pixel that shows this pixel of the window.
    pub(crate) fn to_sent(self, point: [u32; 2]) -> Option<[u32; 2]> {
        middle(point, self.source, self.sent)
    }
}

fn middle(point: [u32; 2], from: [u32; 2], to: [u32; 2]) -> Option<[u32; 2]> {
    let one = |axis: usize| {
        let [at, from, to] = [point[axis], from[axis], to[axis]].map(u64::from);
        // (at + 1/2) * to / from, always below `to`.
        (at < from).then(|| ((2 * at + 1) * to / (2 * from)) as u32)
    };
    Some([one(0)?, one(1)?])
}

/// Tells whether a picture is the last one again. live_voice.py and
/// live_brain.py compare SHA-256 values, so a picture is the same only if
/// every byte is. A looser test would call a click that moved a caret or
/// ticked a small box a click without effect.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct Print([u8; 32]);

impl Print {
    pub(crate) fn of(bytes: &[u8]) -> Self {
        let mut print = [0; 32];
        print.copy_from_slice(digest(&SHA256, bytes).as_ref());
        Self(print)
    }
}

/// No Debug or Clone. The bytes show a person's window.
pub(crate) struct Jpeg {
    bytes: Vec<u8>,
    map: Map,
}

impl Jpeg {
    pub(crate) fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    pub(crate) fn into_bytes(self) -> Vec<u8> {
        self.bytes
    }

    /// Final width and height.
    pub(crate) fn size(&self) -> [u32; 2] {
        self.map.sent
    }

    pub(crate) fn map(&self) -> Map {
        self.map
    }

    pub(crate) fn print(&self) -> Print {
        Print::of(&self.bytes)
    }
}

fn three_quarters(side: u32) -> u32 {
    // Python's round() goes to the even number at a half.
    ((f64::from(side) * 0.75).round_ties_even() as u32).max(1)
}

impl Fit {
    fn size(self, source: [u32; 2]) -> [u32; 2] {
        match self {
            Self::Same => source,
            Self::Longest(most) => {
                let longer = source[0].max(source[1]);
                if longer <= most {
                    return source;
                }
                let factor = f64::from(most) / f64::from(longer);
                source.map(|side| ((f64::from(side) * factor).round_ties_even() as u32).max(1))
            }
            Self::Within(width, height) => within(source, [width.max(1), height.max(1)]),
        }
    }
}

/// Pillow's `thumbnail`: one side fills the box, and the other is the whole
/// number that keeps the shape best.
fn within(source: [u32; 2], [width, height]: [u32; 2]) -> [u32; 2] {
    if source[0] <= width && source[1] <= height {
        return source;
    }
    let shape = f64::from(source[0]) / f64::from(source[1]);
    let nearest = |side: f64, off: &dyn Fn(f64) -> f64| {
        let [low, high] = [side.floor(), side.ceil()];
        (if off(high) < off(low) { high } else { low }).max(1.) as u32
    };
    let [w, h] = [width, height].map(f64::from);
    if w / h >= shape {
        [nearest(h * shape, &|side| (shape - side / h).abs()), height]
    } else {
        let off = |side: f64| if side == 0. { 0. } else { (shape - w / side).abs() };
        [width, nearest(w / shape, &off)]
    }
}

/// Makes the picture on the calling thread. `stop` is asked before each step
/// and once more at the end, so a stopped task never gets one.
pub(crate) fn encode(source: Source<'_>, recipe: &Recipe, stop: &dyn Fn() -> bool) -> Result<Jpeg> {
    let go_on = || if stop() { Err(Refused::Cancelled) } else { Ok(()) };
    go_on()?;
    let full = pixels::read(source, recipe.alpha)?;
    let mut size = recipe.fit.size(full.size);
    let codec = wic::Codec::open()?;
    for _ in 0..recipe.sizes {
        go_on()?;
        // Always from the window's own pixels. Python scales the last try again.
        let smaller = (size != full.size).then(|| scale::scale(&full, size, recipe.filter));
        let picture = smaller.as_ref().unwrap_or(&full);
        for &quality in recipe.qualities {
            go_on()?;
            if let Some(bytes) = codec.jpeg(picture, quality, recipe.max_bytes)? {
                go_on()?;
                let map = Map {
                    source: full.size,
                    sent: size,
                };
                return Ok(Jpeg { bytes, map });
            }
        }
        let next = size.map(three_quarters);
        if next == size {
            break;
        }
        size = next;
    }
    Err(Refused::OverLimit)
}
