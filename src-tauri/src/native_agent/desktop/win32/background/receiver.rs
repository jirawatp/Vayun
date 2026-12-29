//! Mirror the window-local hit test for an approved capture pixel. Never
//! consult visible desktop z-order, send WM_NCHITTEST or invoke a control.
use super::{
    bounds, BackgroundWindow, GetAncestor, GetForegroundWindow, GetWindowThreadProcessId, IsIconic, IsWindowEnabled,
    IsWindowVisible, Result, GA_ROOT, STALE,
};
use std::ptr::null_mut;
use windows_sys::Win32::{
    Foundation::{GetLastError, SetLastError, HWND, POINT, RECT},
    UI::WindowsAndMessaging::{
        ChildWindowFromPointEx, GetClassNameW, GetClientRect, IsWindow, CWP_SKIPINVISIBLE, CWP_SKIPTRANSPARENT,
        GA_PARENT,
    },
};

// This User32 query lives in the optional Graphics::Gdi bindings.
#[link(name = "user32")]
unsafe extern "system" {
    fn MapWindowPoints(from: HWND, to: HWND, points: *mut POINT, count: u32) -> i32;
}

const MAX_DEPTH: usize = 32;

// Store values only. No retained handles or native pointers cross threads.
#[derive(Clone, PartialEq, Eq)]
pub(in crate::native_agent::desktop) struct Receiver(pub(super) Vec<Layer>);

impl Receiver {
    // A text control must also be the current hit when transparent
    // overlays are included. Do not skip disabled or hosted recipients.
    pub(super) fn ends_at(&self, handle: usize, thread: u32) -> bool {
        self.0.last().is_some_and(|last| last.hwnd == handle)
            && self.0.iter().enumerate().all(|(index, layer)| {
                if layer.thread != thread {
                    return false;
                }
                let expected = self.0.get(index + 1).map_or(handle, |next| next.hwnd);
                let [x, y] = layer.point;
                // SAFETY: borrowed window ID and a previously checked client point.
                let hit = unsafe { ChildWindowFromPointEx(layer.hwnd as HWND, POINT { x, y }, CWP_SKIPINVISIBLE) };
                hit as usize == expected
            })
    }
}

#[derive(Clone, PartialEq, Eq)]
pub(super) struct Layer {
    pub(super) hwnd: usize,
    root: usize,
    parent: usize,
    pub(super) pid: u32,
    pub(super) thread: u32,
    class: String,
    available: bool,
    rect: [i32; 4],
    client: [i32; 4],
    point: [i32; 2],
}

fn inside([left, top, right, bottom]: [i32; 4], [x, y]: [i32; 2]) -> bool {
    (left..right).contains(&x) && (top..bottom).contains(&y) && i16::try_from(x).is_ok() && i16::try_from(y).is_ok()
}

fn resolve(
    window: &BackgroundWindow,
    physical: [i32; 2],
    mut read: impl FnMut(usize) -> Result<(Layer, usize)>,
) -> Result<Receiver> {
    let mut chain = Vec::<Layer>::new();
    let mut current = window.hwnd;
    for _ in 0..MAX_DEPTH {
        if current == 0 || chain.iter().any(|entry| entry.hwnd == current) {
            return Err(STALE);
        }
        let (entry, child) = read(current)?;
        // The store app begins at its own window. From there on everything on
        // the way is the app's.
        let app = window
            .app
            .filter(|app| entry.hwnd == app.window || chain.last().is_some_and(|above| above.pid == app.pid));
        let program = app.map_or(window.pid, |app| app.pid);
        if entry.hwnd != current
            || entry.root != window.hwnd
            || entry.pid == 0
            || entry.pid != program
            || entry.thread == 0
            || !entry.available
            || entry.class.is_empty()
            || entry.class.starts_with("HwndWrapper[")
            || entry.class == "#32768"
            || !inside(entry.rect, physical)
            || !inside(entry.client, entry.point)
            || match chain.last() {
                Some(parent) => entry.parent != parent.hwnd,
                None => entry.rect != window.rect,
            }
        {
            return Err(STALE);
        }
        chain.push(entry);
        // ChildWindowFromPointEx returns the parent for its own client
        // area. A null result means outside or unavailable, never a hit.
        if child == current {
            return Ok(Receiver(chain));
        }
        current = child;
    }
    Err(STALE)
}

fn map(from: HWND, to: HWND, mut point: POINT) -> Result<POINT> {
    // SAFETY: the borrowed HWNDs identify coordinate spaces. Map exactly
    // one POINT, including for mirrored clients. Zero can mean no offset.
    unsafe {
        SetLastError(0);
        if MapWindowPoints(from, to, &mut point, 1) == 0 && GetLastError() != 0 {
            return Err(STALE);
        }
    }
    Ok(point)
}

fn sample(handle: usize, [x, y]: [i32; 2]) -> Result<(Layer, usize)> {
    let hwnd = handle as HWND;
    let mut pid = 0;
    let mut client = RECT::default();
    let mut name = [0u16; 258];
    // SAFETY: HWNDs are borrowed identifiers only. All output buffers are
    // caller-owned. The child search deliberately includes disabled windows
    // so a disabled recipient cannot expose a different target underneath.
    unsafe {
        let thread = GetWindowThreadProcessId(hwnd, &mut pid);
        let length = GetClassNameW(hwnd, name.as_mut_ptr(), name.len() as i32);
        if thread == 0 || length <= 0 || length as usize >= name.len() - 1 || GetClientRect(hwnd, &mut client) == 0 {
            return Err(STALE);
        }
        let point = map(null_mut(), hwnd, POINT { x, y })?;
        let back = map(hwnd, null_mut(), point)?;
        let client = [client.left, client.top, client.right, client.bottom];
        if [back.x, back.y] != [x, y] || !inside(client, [point.x, point.y]) {
            return Err(STALE);
        }
        let child = ChildWindowFromPointEx(hwnd, point, CWP_SKIPINVISIBLE | CWP_SKIPTRANSPARENT);
        let mut owner = 0;
        let entry = Layer {
            hwnd: handle,
            root: GetAncestor(hwnd, GA_ROOT) as usize,
            parent: GetAncestor(hwnd, GA_PARENT) as usize,
            pid,
            thread,
            class: String::from_utf16(&name[..length as usize]).map_err(|_| STALE)?,
            rect: bounds(hwnd)?,
            client,
            point: [point.x, point.y],
            available: IsWindow(hwnd) != 0
                && IsWindowVisible(hwnd) != 0
                && IsWindowEnabled(hwnd) != 0
                && IsIconic(hwnd) == 0
                && GetWindowThreadProcessId(hwnd, &mut owner) == thread
                && owner == pid,
        };
        Ok((entry, child as usize))
    }
}

impl BackgroundWindow {
    pub(in crate::native_agent::desktop) fn receiver(&self, physical: [i32; 2]) -> Result<Receiver> {
        let mut owner = 0;
        // SAFETY: sample the foreground HWND and its owner without changing
        // activation. The caller separately verifies the original capture.
        let front = unsafe {
            let front = GetForegroundWindow();
            if front.is_null() || GetWindowThreadProcessId(front, &mut owner) == 0 || owner == 0 || owner == self.pid {
                return Err(STALE);
            }
            front
        };
        let receiver = resolve(self, physical, |handle| sample(handle, physical))?;
        // SAFETY: this is a read-only comparison of borrowed identifiers.
        if unsafe { GetForegroundWindow() } != front {
            return Err(STALE);
        }
        Ok(receiver)
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::store_app::Content;

    const POINT_ON_SCREEN: [i32; 2] = [-12, 21];

    fn window() -> BackgroundWindow {
        BackgroundWindow {
            hwnd: 1,
            pid: 7,
            app: None,
            title: "Offline".into(),
            process: "example".into(),
            rect: [-50, 0, 50, 100],
            extended: [-50, 0, 50, 100],
        }
    }

    fn layer(hwnd: usize) -> Layer {
        Layer {
            hwnd,
            root: 1,
            parent: hwnd - 1,
            pid: 7,
            thread: 9,
            class: "TestWindow".into(),
            available: true,
            rect: window().rect,
            client: [0, 0, 100, 100],
            point: [38, 21],
        }
    }

    pub(in crate::native_agent::desktop::win32::background) fn ends_in(hwnd: usize) -> Receiver {
        Receiver((1..=hwnd).map(layer).collect())
    }

    fn path(middle: Layer) -> Result<Receiver> {
        resolve(&window(), POINT_ON_SCREEN, |id| {
            Ok((if id == 2 { middle.clone() } else { layer(id) }, (id + 1).min(3)))
        })
    }

    #[test]
    fn every_ancestor_belongs_to_the_original_enabled_client_path() {
        fn transferable<T: Send + Sync + Clone + Eq>() {}
        transferable::<Receiver>();
        let valid = path(layer(2)).unwrap();
        assert!(valid == path(layer(2)).unwrap());
        for bad in [
            Layer { pid: 8, ..layer(2) },
            Layer { thread: 0, ..layer(2) },
            Layer { parent: 8, ..layer(2) },
            Layer { root: 9, ..layer(2) },
            Layer {
                available: false,
                ..layer(2)
            },
            Layer {
                point: [100, 20],
                ..layer(2)
            },
            Layer {
                point: [0, -1],
                ..layer(2)
            },
            Layer {
                class: "HwndWrapper[Test]".into(),
                ..layer(2)
            },
        ] {
            assert!(path(bad).is_err());
        }
        for changed in [
            Layer { thread: 8, ..layer(2) },
            Layer {
                rect: [-48, 0, 50, 100],
                ..layer(2)
            },
            Layer {
                client: [0, 0, 99, 100],
                ..layer(2)
            },
            Layer {
                point: [39, 21],
                ..layer(2)
            },
        ] {
            assert!(valid != path(changed).unwrap());
        }
    }

    #[test]
    fn a_store_app_is_reached_through_its_frame_and_only_there() {
        let mut frame = window();
        frame.app = Some(Content { window: 2, pid: 8 });
        // The program of each window on the way: the frame, the app, its field.
        let path = |window: &BackgroundWindow, pids: [u32; 3]| {
            let entry = |id: usize| Layer {
                pid: pids[id - 1],
                ..layer(id)
            };
            resolve(window, POINT_ON_SCREEN, |id| Ok((entry(id), (id + 1).min(3))))
        };
        assert!(path(&frame, [7, 8, 8]).is_ok());
        for pids in [[7, 8, 9], [7, 8, 7], [7, 7, 8], [7, 7, 7], [8, 8, 8], [7, 9, 9]] {
            assert!(path(&frame, pids).is_err(), "{pids:?}");
        }
        assert!(path(&window(), [7, 8, 8]).is_err(), "no store app");
        // Not every part of the frame is the app.
        frame.app = Some(Content { window: 5, pid: 8 });
        assert!(path(&frame, [7, 7, 7]).is_ok());
        assert!(path(&frame, [7, 8, 8]).is_err());
    }

    #[test]
    fn unresolved_stale_and_unbounded_chains_never_fall_back_to_the_root() {
        let check = |next: fn(usize) -> usize| resolve(&window(), POINT_ON_SCREEN, |id| Ok((layer(id), next(id))));
        assert!(check(|_| 0).is_err());
        assert!(check(|id| 3 - id).is_err());
        assert!(check(|id| id + 1).is_err());
        assert!(check(|id| (id + 1).min(MAX_DEPTH)).is_ok());
        let mut moved = window();
        moved.rect[0] += 1;
        assert!(resolve(&moved, POINT_ON_SCREEN, |id| Ok((layer(id), id))).is_err());
        assert!(resolve(&window(), [50, 5], |id| Ok((layer(id), id))).is_err());
    }
}
