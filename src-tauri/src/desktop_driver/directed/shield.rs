// Copyright (c) Huawei Technologies Co., Ltd. 2026. All rights reserved.
// Ported to Rust and changed by Vayun from the openJiuwen computer-use Windows driver
// (https://github.com/openJiuwen-ai/computer-use, commit a42ba925ad758566959737faf4af3d5f4f3e957c,
// os_adapter/windows/Sources/Control/Directed/DirectedDragHandoff.cs, Sources/Preview/DesktopDecorationWindow.cs). Licensed under the Apache License, Version 2.0. See LICENSE.
//! A thin blue window directly over the target while we drag in it, below
//! everything that covers the target. It shows the person that a drag is
//! running, and it takes their first touch: a real button must never reach
//! a window that already believes its button is down.

/// What the shield answers to a message, and whether the person takes over.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Reply {
    answer: isize,
    touched: bool,
}

/// `moved`: the real cursor is not where it was. Showing a window under a
/// cursor that rests creates a move as well. `None`: nothing special.
fn reply(message: u32, moved: bool) -> Option<Reply> {
    let quiet = |answer| Some(Reply { answer, touched: false });
    let touch = |answer, touched| Some(Reply { answer, touched });
    match message {
        // WM_NCHITTEST: all of it is ours, not the window behind it.
        0x84 => quiet(1),
        // WM_GETOBJECT: nothing to read here.
        0x3d => quiet(0),
        // WM_MOUSEACTIVATE: do not come to the front, and keep the click.
        0x21 => touch(4, true),
        0x200 => touch(0, moved),
        0x201..=0x20e => touch(0, true),
        _ => None,
    }
}

const FILL: [u8; 4] = premultiplied(34, 57, 117, 200);
const EDGE: [u8; 4] = premultiplied(238, 36, 92, 164);
const BAND: [u8; 4] = premultiplied(245, 25, 65, 123);
const EDGE_WIDTH: usize = 4;
const BAND_SIZE: [usize; 2] = [76, 26];

/// Blue, green, red, alpha, as a layered window wants them.
const fn premultiplied(alpha: u8, red: u8, green: u8, blue: u8) -> [u8; 4] {
    const fn scale(color: u8, alpha: u8) -> u8 {
        ((color as u16 * alpha as u16 + 127) / 255) as u8
    }
    [scale(blue, alpha), scale(green, alpha), scale(red, alpha), alpha]
}

/// The first frame has no caption: fonts can be slow to load, and the shield
/// must work before that.
fn paint(pixels: &mut [u8], [width, height]: [usize; 2], caption: bool) {
    for (row, line) in pixels.chunks_exact_mut(width * 4).enumerate() {
        for (column, pixel) in line.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let edge = row.min(column).min(height - 1 - row).min(width - 1 - column) < EDGE_WIDTH;
            let band = caption && column < BAND_SIZE[0] && row < BAND_SIZE[1];
            pixel.copy_from_slice(match (band, edge) {
                (true, _) => &BAND,
                (_, true) => &EDGE,
                _ => &FILL,
            });
        }
    }
}

/// GDI writes text without looking at the alpha byte.
fn repair(pixels: &mut [u8], width: usize) {
    for line in pixels.chunks_exact_mut(width * 4).take(BAND_SIZE[1]) {
        for pixel in line.as_chunks_mut::<4>().0.iter_mut().take(BAND_SIZE[0]) {
            let alpha = BAND[3];
            pixel[3] = alpha;
            for color in &mut pixel[..3] {
                *color = (*color).min(alpha);
            }
        }
    }
}

#[cfg(all(windows, feature = "native-runtime"))]
pub(super) use window::show;

#[cfg(all(windows, feature = "native-runtime"))]
mod window {
    use super::{paint, repair, reply, BAND_SIZE};
    use crate::desktop_driver::{
        directed::{
            point::unavailable,
            system::{Point, Shield, Win32},
        },
        directory::{identity::Window, system::Hwnd},
        screen::Rect,
        wire::Result,
    };
    use std::{
        cell::RefCell,
        panic::{catch_unwind, AssertUnwindSafe},
        ptr::{null, null_mut},
        sync::{
            atomic::{AtomicBool, Ordering},
            mpsc::{self, Receiver, RecvTimeoutError, Sender},
            Arc, Mutex, PoisonError,
        },
        time::{Duration, Instant},
    };
    use windows_sys::{
        core::w,
        Win32::{
            Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM},
            Graphics::Gdi::{
                ClientToScreen, CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, DrawTextW, GetDC,
                GetStockObject, ReleaseDC, SelectObject, SetBkMode, SetTextColor, AC_SRC_ALPHA, AC_SRC_OVER,
                BITMAPINFO, BITMAPINFOHEADER, BI_RGB, BLENDFUNCTION, DEFAULT_GUI_FONT, DIB_RGB_COLORS, DT_CENTER,
                DT_SINGLELINE, DT_VCENTER, HBITMAP, HDC, HGDIOBJ, TRANSPARENT,
            },
            System::LibraryLoader::GetModuleHandleW,
            UI::WindowsAndMessaging::{
                CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetClientRect, GetSystemMetrics,
                GetWindow, GetWindowLongPtrW, PeekMessageW, RegisterClassW, SetWindowPos, UpdateLayeredWindow,
                GWL_EXSTYLE, GW_HWNDPREV, HWND_TOP, HWND_TOPMOST, MSG, PM_REMOVE, SM_CXVIRTUALSCREEN,
                SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN, SWP_NOACTIVATE, SWP_NOMOVE,
                SWP_NOOWNERZORDER, SWP_NOSIZE, SWP_NOZORDER, SWP_SHOWWINDOW, ULW_ALPHA, WNDCLASSW, WS_EX_LAYERED,
                WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
            },
        },
    };

    const FRAME: Duration = Duration::from_millis(12);
    const CLOSE: Duration = Duration::from_millis(600);
    /// Larger than any real display.
    const PIXELS: usize = 64_000_000;

    struct State {
        win: Arc<dyn Win32>,
        touched: AtomicBool,
        lost: AtomicBool,
        cursor: Mutex<Option<Point>>,
    }

    impl State {
        /// The real cursor is somewhere else than last time.
        fn moved(&self) -> bool {
            let now = self.win.cursor();
            let mut last = self.cursor.lock().unwrap_or_else(PoisonError::into_inner);
            let moved = last.is_some() && now.is_some() && *last != now;
            *last = now.or(*last);
            moved
        }
    }

    thread_local! {
        /// Set on the shield's own thread only.
        static STATE: RefCell<Option<Arc<State>>> = const { RefCell::new(None) };
    }

    unsafe extern "system" fn procedure(window: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        // Nothing may unwind into Windows. A panic counts as a touch.
        let handled = catch_unwind(AssertUnwindSafe(|| {
            STATE.with(|state| {
                let state = state.try_borrow().ok()?;
                let state = state.as_ref()?;
                let moved = message == 0x200 && state.moved();
                let reply = reply(message, moved)?;
                if reply.touched {
                    state.touched.store(true, Ordering::Release);
                }
                Some(reply.answer)
            })
        }));
        if let Ok(Some(answer)) = handled {
            return answer;
        }
        // SAFETY: passes on exactly what Windows handed in.
        unsafe { DefWindowProcW(window, message, wparam, lparam) }
    }

    struct Surface(HWND);

    impl Drop for Surface {
        fn drop(&mut self) {
            // SAFETY: created by `Surface::open` on this thread, destroyed once.
            unsafe { DestroyWindow(self.0) };
        }
    }

    /// A picture in memory that GDI can draw on.
    struct Canvas {
        screen: HDC,
        dc: HDC,
        bitmap: HBITMAP,
        before: HGDIOBJ,
        bits: *mut u8,
        length: usize,
    }

    impl Drop for Canvas {
        fn drop(&mut self) {
            // SAFETY: each value came from the matching call in `new`. The
            // bitmap is deselected before it is deleted.
            unsafe {
                if !self.before.is_null() {
                    SelectObject(self.dc, self.before);
                }
                if !self.bitmap.is_null() {
                    DeleteObject(self.bitmap);
                }
                if !self.dc.is_null() {
                    DeleteDC(self.dc);
                }
                ReleaseDC(null_mut(), self.screen);
            }
        }
    }

    impl Canvas {
        fn new([width, height]: [usize; 2]) -> Option<Self> {
            let info = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: width as i32,
                    // Negative: the first row is the top one.
                    biHeight: -(height as i32),
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB,
                    ..Default::default()
                },
                ..Default::default()
            };
            // SAFETY: a null window means the screen. The header describes a
            // 32-bit picture, and `bits` is a valid place for its address.
            unsafe {
                let screen = GetDC(null_mut());
                if screen.is_null() {
                    return None;
                }
                let mut canvas = Self {
                    screen,
                    dc: CreateCompatibleDC(screen),
                    bitmap: null_mut(),
                    before: null_mut(),
                    bits: null_mut(),
                    length: width * height * 4,
                };
                if canvas.dc.is_null() {
                    return None;
                }
                let mut bits = null_mut();
                canvas.bitmap = CreateDIBSection(screen, &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
                if canvas.bitmap.is_null() || bits.is_null() {
                    return None;
                }
                canvas.bits = bits.cast();
                canvas.before = SelectObject(canvas.dc, canvas.bitmap);
                (!canvas.before.is_null()).then_some(canvas)
            }
        }

        fn pixels(&mut self) -> &mut [u8] {
            // SAFETY: the section has exactly this many bytes, lives as long
            // as `self`, and GDI does not draw while the borrow exists.
            unsafe { std::slice::from_raw_parts_mut(self.bits, self.length) }
        }

        fn caption(&mut self, width: usize) {
            let mut area = RECT {
                left: 0,
                top: 0,
                right: BAND_SIZE[0] as i32,
                bottom: BAND_SIZE[1] as i32,
            };
            // SAFETY: our own device context, a stock font that is never
            // deleted, static text and one valid rectangle.
            unsafe {
                let before = SelectObject(self.dc, GetStockObject(DEFAULT_GUI_FONT));
                SetBkMode(self.dc, TRANSPARENT as i32);
                SetTextColor(self.dc, 0x00ff_ffff);
                DrawTextW(
                    self.dc,
                    w!("Vayun"),
                    -1,
                    &mut area,
                    DT_CENTER | DT_VCENTER | DT_SINGLELINE,
                );
                SelectObject(self.dc, before);
                windows_sys::Win32::Graphics::Gdi::GdiFlush();
            }
            repair(self.pixels(), width);
        }
    }

    impl Surface {
        fn open() -> Option<Self> {
            let class = w!("VayunDragShield");
            // SAFETY: static names, a static procedure with the required
            // signature, and plain values. A second registration of the same
            // class fails without any effect.
            let window = unsafe {
                let instance = GetModuleHandleW(null());
                RegisterClassW(&WNDCLASSW {
                    lpfnWndProc: Some(procedure),
                    hInstance: instance,
                    lpszClassName: class,
                    ..Default::default()
                });
                CreateWindowExW(
                    WS_EX_NOACTIVATE | WS_EX_LAYERED | WS_EX_TOOLWINDOW,
                    class,
                    w!("Vayun"),
                    WS_POPUP,
                    0,
                    0,
                    1,
                    1,
                    null_mut(),
                    null_mut(),
                    instance,
                    null(),
                )
            };
            (!window.is_null()).then_some(Self(window))
        }

        /// Directly over the target and under whatever covers it. No other
        /// window changes its place, and none is activated.
        fn place(&self, target: Hwnd) -> bool {
            const KEEP: u32 = SWP_NOSIZE | SWP_NOMOVE | SWP_NOACTIVATE | SWP_SHOWWINDOW | SWP_NOOWNERZORDER;
            // SAFETY: window handles as plain values. Windows checks them.
            unsafe {
                let above = GetWindow(target.raw(), GW_HWNDPREV);
                if above == self.0 {
                    return SetWindowPos(self.0, null_mut(), 0, 0, 0, 0, KEEP | SWP_NOZORDER) != 0;
                }
                let after = match above.is_null() {
                    false => above,
                    // Nothing is above it. A topmost target is over every
                    // normal window, so the shield has to be topmost too.
                    true if GetWindowLongPtrW(target.raw(), GWL_EXSTYLE) as u32 & WS_EX_TOPMOST != 0 => HWND_TOPMOST,
                    true => HWND_TOP,
                };
                SetWindowPos(self.0, after, 0, 0, 0, 0, KEEP) != 0
            }
        }

        fn draw(&self, area: Rect, caption: bool) -> bool {
            let Some([width, height]) = area.size().map(|size| size.map(|side| side as usize)) else {
                return false;
            };
            if width.checked_mul(height).is_none_or(|count| count > PIXELS) {
                return false;
            }
            let Some(mut canvas) = Canvas::new([width, height]) else {
                return false;
            };
            let caption = caption && width >= BAND_SIZE[0] && height >= BAND_SIZE[1];
            paint(canvas.pixels(), [width, height], caption);
            if caption {
                canvas.caption(width);
            }
            let blend = BLENDFUNCTION {
                BlendOp: AC_SRC_OVER as u8,
                BlendFlags: 0,
                SourceConstantAlpha: 255,
                AlphaFormat: AC_SRC_ALPHA as u8,
            };
            let place = POINT {
                x: area.left,
                y: area.top,
            };
            let size = SIZE {
                cx: width as i32,
                cy: height as i32,
            };
            // SAFETY: our own window and picture. All structs outlive the call.
            unsafe {
                UpdateLayeredWindow(
                    self.0,
                    canvas.screen,
                    &place,
                    &size,
                    canvas.dc,
                    &POINT { x: 0, y: 0 },
                    0,
                    &blend,
                    ULW_ALPHA,
                ) != 0
            }
        }
    }

    /// The visible part of the target's content.
    fn content(win: &dyn Win32, target: &Window) -> Option<Rect> {
        target.validate().ok()?;
        let window = target.hwnd();
        if win.minimised(window) || !win.visible(window) {
            return None;
        }
        let (mut size, mut origin) = (RECT::default(), POINT::default());
        // SAFETY: two valid, exclusive buffers and plain values.
        let [left, top, width, height] = unsafe {
            if GetClientRect(window.raw(), &mut size) == 0 || ClientToScreen(window.raw(), &mut origin) == 0 {
                return None;
            }
            [
                SM_XVIRTUALSCREEN,
                SM_YVIRTUALSCREEN,
                SM_CXVIRTUALSCREEN,
                SM_CYVIRTUALSCREEN,
            ]
            .map(|metric| GetSystemMetrics(metric))
        };
        let area = Rect {
            left: origin.x.max(left),
            top: origin.y.max(top),
            right: origin.x.saturating_add(size.right).min(left.saturating_add(width)),
            bottom: origin.y.saturating_add(size.bottom).min(top.saturating_add(height)),
        };
        area.size().map(|_| area)
    }

    fn run(state: &Arc<State>, target: &Window, stop: &Receiver<()>, ready: &Sender<()>) {
        let Some(surface) = Surface::open() else { return };
        let (mut drawn, mut captioned, mut shown) = (None, false, false);
        loop {
            let Some(area) = content(&*state.win, target) else {
                return;
            };
            if drawn != Some(area) || !captioned && shown {
                if !surface.draw(area, shown) {
                    return;
                }
                captioned = shown;
                drawn = Some(area);
            }
            if !surface.place(target.hwnd()) {
                return;
            }
            if !std::mem::replace(&mut shown, true) && ready.send(()).is_err() {
                return;
            }
            let mut message = MSG::default();
            // SAFETY: a valid, exclusive buffer, filled before it is used.
            unsafe {
                while PeekMessageW(&mut message, null_mut(), 0, 0, PM_REMOVE) != 0 {
                    DispatchMessageW(&message);
                }
            }
            match stop.recv_timeout(FRAME) {
                Err(RecvTimeoutError::Timeout) => {}
                _ => return,
            }
        }
    }

    struct Shown {
        state: Arc<State>,
        stop: Option<Sender<()>>,
        ended: Receiver<bool>,
        closed: Option<bool>,
    }

    impl Shield for Shown {
        fn touched(&self) -> bool {
            self.state.touched.load(Ordering::Acquire)
        }

        fn lost(&self) -> bool {
            self.state.lost.load(Ordering::Acquire)
        }

        fn close(&mut self) -> bool {
            if let Some(closed) = self.closed {
                return closed;
            }
            drop(self.stop.take());
            let closed = self.ended.recv_timeout(CLOSE).unwrap_or(false);
            self.closed = Some(closed);
            closed
        }
    }

    impl Drop for Shown {
        fn drop(&mut self) {
            self.close();
        }
    }

    pub(in crate::desktop_driver::directed) fn show(
        win: Arc<dyn Win32>,
        root: &Window,
        limit: Duration,
        stop: &mut dyn FnMut() -> Result<()>,
    ) -> Result<Box<dyn Shield>> {
        const FAILED: crate::desktop_driver::wire::Failure =
            unavailable("the sign for a running drag could not be shown, so nothing was dragged");
        let state = Arc::new(State {
            // Before the window exists: a cursor that rests is no touch.
            cursor: Mutex::new(win.cursor()),
            win,
            touched: AtomicBool::new(false),
            lost: AtomicBool::new(false),
        });
        let ((quit, stopped), (ready, started), (end, ended)) = (mpsc::channel(), mpsc::channel(), mpsc::channel());
        let (own, target) = (state.clone(), root.clone());
        std::thread::Builder::new()
            .name("driver-shield".into())
            .spawn(move || {
                STATE.with(|slot| slot.replace(Some(own.clone())));
                let _ = catch_unwind(AssertUnwindSafe(|| run(&own, &target, &stopped, &ready)));
                own.lost.store(true, Ordering::Release);
                drop(ready);
                let _ = end.send(true);
            })
            .map_err(|_| FAILED)?;
        let shown = Shown {
            state,
            stop: Some(quit),
            ended,
            closed: None,
        };
        let end = Instant::now() + limit;
        loop {
            stop()?;
            let left = end.saturating_duration_since(Instant::now());
            match started.recv_timeout(left.min(Duration::from_millis(20))) {
                Ok(()) => return Ok(Box::new(shown)),
                Err(RecvTimeoutError::Timeout) if !left.is_zero() => {}
                Err(_) => return Err(FAILED),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_real_touch_takes_over_and_a_resting_cursor_does_not() {
        let touched = |message, moved| reply(message, moved).is_some_and(|reply| reply.touched);
        assert!(!touched(0x200, false) && touched(0x200, true));
        for message in [0x201, 0x204, 0x207, 0x20a, 0x20e, 0x21] {
            assert!(touched(message, false), "{message:#x}");
        }
        // It keeps the click for itself and stays behind.
        assert_eq!(reply(0x21, false).unwrap().answer, 4);
        assert_eq!(reply(0x84, false), reply(0x84, true));
        assert_eq!(
            reply(0x84, false).unwrap(),
            Reply {
                answer: 1,
                touched: false
            }
        );
        assert!([0x0f, 0x20f, 0x100, 0x1f]
            .into_iter()
            .all(|message| reply(message, true).is_none()));
    }

    #[test]
    fn the_picture_is_see_through_with_an_edge_and_a_caption() {
        let size = [100, 60];
        let mut pixels = vec![0; 100 * 60 * 4];
        let at =
            |pixels: &[u8], x: usize, y: usize| -> [u8; 4] { pixels[(y * 100 + x) * 4..][..4].try_into().unwrap() };
        paint(&mut pixels, size, false);
        assert_eq!(at(&pixels, 50, 30), FILL);
        for (x, y) in [(0, 30), (3, 30), (99, 30), (50, 0), (50, 59), (50, 56)] {
            assert_eq!(at(&pixels, x, y), EDGE, "{x} {y}");
        }
        assert_eq!(at(&pixels, 4, 30), FILL);
        paint(&mut pixels, size, true);
        assert_eq!(at(&pixels, 10, 10), BAND);
        assert_eq!(at(&pixels, 90, 40), FILL);
        // As GDI leaves a letter: full colour, no alpha.
        pixels[..4].copy_from_slice(&[255, 255, 255, 0]);
        repair(&mut pixels, 100);
        assert_eq!(at(&pixels, 0, 0), [245; 4]);
        // Smaller than its own edge.
        let mut tiny = vec![0; 4];
        paint(&mut tiny, [1, 1], false);
        assert_eq!(tiny, EDGE);
        for pixel in [FILL, EDGE, BAND] {
            assert!(pixel[..3].iter().all(|color| *color <= pixel[3]));
        }
    }
}
