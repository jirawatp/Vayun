//! One image resampler for everything that makes a picture smaller: the
//! locator's input and the driver's window pictures. The filter itself is in
//! `vayun_vision`, which every release build compiles for speed.
pub(crate) use vayun_vision::scale::Pixel;
#[cfg(windows)]
use vayun_vision::scale::{Order, Scaler};

/// A rectangle of an image. `stride` is the length of a whole row in pixels.
/// Only the locator has pictures with more around them.
#[cfg(windows)]
#[derive(Clone, Copy)]
pub(crate) struct View<'a> {
    pub(crate) pixels: &'a [Pixel],
    pub(crate) stride: usize,
    pub(crate) w: usize,
    pub(crate) h: usize,
}

#[cfg(windows)]
impl View<'_> {
    /// `None` when there is no memory for the result.
    pub(crate) fn resize(self, w: usize, h: usize) -> Option<Vec<Pixel>> {
        let mut scaler = Scaler::new([self.w, self.h], [w, h], Order::Rgb)?;
        for y in 0..self.h {
            scaler.push(self.pixels[y * self.stride..][..self.w].as_flattened());
        }
        scaler.finish()
    }
}
