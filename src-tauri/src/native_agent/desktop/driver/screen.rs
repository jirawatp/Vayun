//! One whole display through the same connection as the window in front: its
//! picture, and a click on a window that the picture shows.
use super::{
    check_cancel, json, Access, Arc, AtomicBool, Driver, Frame, Image, Result, Value, WriteGuard, INVALID,
    MAX_DIMENSION,
};
use crate::native_agent::desktop::win32::OverGuard;

impl Driver {
    pub(in crate::native_agent::desktop) fn capture_display(
        &mut self,
        name: &str,
        cancel: &Arc<AtomicBool>,
    ) -> Result<Frame> {
        if self.access != Access::Foreground || self.scope.is_some() {
            return Err(INVALID);
        }
        check_cancel(cancel)?;
        let target = json!({"session": self.session, "instance":null, "rootWindow":null,
            "surface":null, "node":null, "capture":null});
        let operation = self.begin(&target, None, cancel)?;
        let pixels = self.call(
            "capture",
            json!({"operation":operation, "target":target, "kind":"display", "display":name,
                "maxDimension":MAX_DIMENSION}),
            None,
            cancel,
        )?;
        self.finish(&operation, cancel)?;
        Image::unpack_display(pixels, name)
    }

    /// One click on the window that `guard` proves, at its point on the
    /// desktop. `capture` is the last picture of that display.
    pub(in crate::native_agent::desktop) fn click_over(
        &mut self,
        [button, capture]: [&str; 2],
        count: u8,
        guard: OverGuard,
        cancel: &Arc<AtomicBool>,
    ) -> Result<()> {
        if self.access != Access::Foreground {
            return Err(INVALID);
        }
        guard.check()?;
        let ([x, y], (window, process)) = (guard.over.point(), guard.over.identity());
        let intent: Value = json!({"kind":"click", "globalInput":true, "parameters":{"button":button, "count":count,
            "screenPoint":{"capture":capture, "x":x, "y":y, "window":window, "process":process}}});
        self.send_global(intent, WriteGuard::Over(guard), cancel)
    }
}
