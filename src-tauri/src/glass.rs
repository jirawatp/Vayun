//! The bar's glass on Windows: the blurred desktop, drawn by the system compositor inside a rounded, anti-aliased clip.
//!
//! Tauri's acrylic effect (DWM's system backdrop) is not used. It fills the whole square window, so its corners show
//! outside the bar's curve (a window region does not cut it), and it turns flat grey whenever the bar is not the
//! active window, which is nearly always while a task runs.

use tauri::{WebviewWindow, WindowEvent};
use windows::core::{Interface, Result};
use windows::Foundation::Size;
use windows::System::{DispatcherQueue, DispatcherQueueController};
use windows::UI::Composition::Desktop::DesktopWindowTarget;
use windows::UI::Composition::{CompositionRoundedRectangleGeometry, Compositor, ContainerVisual};
use windows::UI::ViewManagement::UISettings;
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_USE_HOSTBACKDROPBRUSH};
use windows::Win32::System::WinRT::Composition::ICompositorDesktopInterop;
use windows::Win32::System::WinRT::{
    CreateDispatcherQueueController, DispatcherQueueOptions, DQTAT_COM_NONE, DQTYPE_THREAD_CURRENT,
};
use windows::UI::Color;
use windows_numerics::Vector2;

use crate::app::BAR_RADIUS;

/// Over the blur, as dark as the Mac's HUD material: white text stays legible over a white window.
const TINT: Color = Color { A: 110, R: 18, G: 20, B: 30 };
/// Without the blur (Windows 10, or transparency effects turned off): dark enough to read on its own.
const SOLID: Color = Color { A: 235, R: 40, G: 43, B: 54 };

/// Kept for the window's life: dropping the target or the queue takes the glass off the screen.
struct Glass {
    _queue: Option<DispatcherQueueController>,
    _target: DesktopWindowTarget,
    root: ContainerVisual,
    clip: CompositionRoundedRectangleGeometry,
}

impl Glass {
    /// `hwnd` must be a live window of this thread.
    fn new(hwnd: HWND) -> Result<Self> {
        let queue = dispatcher_queue()?;
        let compositor = Compositor::new()?;
        let interop: ICompositorDesktopInterop = compositor.cast()?;
        // SAFETY: the caller's window is live. Not topmost: the glass lies under the web view, a child window.
        let target = unsafe { interop.CreateDesktopWindowTarget(hwnd, false)? };
        let root = compositor.CreateContainerVisual()?;
        let clip = compositor.CreateRoundedRectangleGeometry()?;
        root.SetClip(&compositor.CreateGeometricClipWithGeometry(&clip)?)?;

        let blurred = UISettings::new()?.AdvancedEffectsEnabled()? && allow_backdrop(hwnd);
        if blurred {
            let backdrop = compositor.CreateSpriteVisual()?;
            backdrop.SetRelativeSizeAdjustment(Vector2 { X: 1.0, Y: 1.0 })?;
            backdrop.SetBrush(&compositor.CreateHostBackdropBrush()?)?;
            root.Children()?.InsertAtBottom(&backdrop)?;
        }
        let tint = compositor.CreateSpriteVisual()?;
        tint.SetRelativeSizeAdjustment(Vector2 { X: 1.0, Y: 1.0 })?;
        tint.SetBrush(&compositor.CreateColorBrushWithColor(if blurred { TINT } else { SOLID })?)?;
        root.Children()?.InsertAtTop(&tint)?;
        target.SetRoot(&root)?;
        Ok(Self { _queue: queue, _target: target, root, clip })
    }

    /// Fits the glass to the window, in physical pixels.
    fn fit(&self, size: Size, scale: f64) -> Result<()> {
        let size = Vector2 { X: size.Width, Y: size.Height };
        let radius = (BAR_RADIUS * scale) as f32;
        self.root.SetSize(size)?;
        self.clip.SetSize(size)?;
        self.clip.SetCornerRadius(Vector2 { X: radius, Y: radius })
    }
}

/// The compositor needs a dispatcher queue on its thread; one is made unless the thread has it already.
fn dispatcher_queue() -> Result<Option<DispatcherQueueController>> {
    if DispatcherQueue::GetForCurrentThread().is_ok() {
        return Ok(None);
    }
    let options = DispatcherQueueOptions {
        dwSize: std::mem::size_of::<DispatcherQueueOptions>() as u32,
        threadType: DQTYPE_THREAD_CURRENT,
        apartmentType: DQTAT_COM_NONE,
    };
    // SAFETY: a plain call with a filled-in struct.
    unsafe { CreateDispatcherQueueController(options) }.map(Some)
}

/// Lets the window's compositor read what is behind it. Windows 11 only: false on Windows 10.
fn allow_backdrop(hwnd: HWND) -> bool {
    let on = windows::core::BOOL::from(true);
    // SAFETY: the window is live, and the attribute is a BOOL of the size given.
    unsafe {
        DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_HOSTBACKDROPBRUSH,
            (&raw const on).cast(),
            std::mem::size_of_val(&on) as u32,
        )
    }
    .is_ok()
}

/// Puts the glass under the bar's page and keeps it fitted as the bar changes size or moves to another screen.
// ponytail: transparency effects are read once; turning them on or off shows after a restart.
pub fn round_corners(window: &WebviewWindow) {
    let made = window.hwnd().map_err(|error| error.to_string()).and_then(|hwnd| {
        // Tauri's handle, by value: its `windows` crate may be another version than ours.
        Glass::new(HWND(hwnd.0 as _)).map_err(|error| error.to_string())
    });
    let glass = match made {
        Ok(glass) => glass,
        Err(error) => return diagnostic!("Vayun: could not draw the bar's glass: {error}"),
    };
    let bar = window.clone();
    let fit = move || {
        let (Ok(size), Ok(scale)) = (bar.inner_size(), bar.scale_factor()) else { return };
        let size = Size { Width: size.width as f32, Height: size.height as f32 };
        if let Err(error) = glass.fit(size, scale) {
            diagnostic!("Vayun: could not fit the bar's glass: {error}");
        }
    };
    fit();
    window.on_window_event(move |event| {
        if matches!(event, WindowEvent::Resized(_) | WindowEvent::ScaleFactorChanged { .. }) {
            fit();
        }
    });
}
