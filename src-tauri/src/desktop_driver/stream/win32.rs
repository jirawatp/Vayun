//! The stream mode as a process: its pipes, its memory and the display.
use super::{options::Options, serve, Memory, Result, Watched, World, Writer, DONE, STOPPED, SYSTEM, USAGE};
use crate::{
    desktop_driver::{
        capture::win32 as surface,
        directory::{
            system::{Hwnd, System},
            win32 as directory,
        },
        graphics::{display_item, item_size, Apartment, Capture, Device, Events, Frame, Readback},
        process::{physical_pixels, pipes, Parent},
        screen::{win32 as screen, Desktop, Power, Rect},
    },
    native_agent::region::windows::now_ns,
};
use serde_json::json;
use std::{
    ffi::OsString,
    fs::File,
    io::Write as _,
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    ptr::{null, NonNull},
    rc::Rc,
    sync::{
        atomic::{fence, AtomicU64, Ordering},
        Arc, Condvar, Mutex, PoisonError,
    },
    time::{Duration, Instant},
};
use windows::Win32::Graphics::Gdi::HMONITOR;
use windows_sys::Win32::{
    Foundation::{GetLastError, ERROR_ALREADY_EXISTS, INVALID_HANDLE_VALUE, POINT},
    Graphics::Gdi::{GetMonitorInfoW, MonitorFromPoint, MONITORINFO, MONITOR_DEFAULTTONULL},
    System::{
        Memory::{
            CreateFileMappingW, MapViewOfFile, UnmapViewOfFile, FILE_MAP_WRITE, MEMORY_MAPPED_VIEW_ADDRESS,
            PAGE_READWRITE,
        },
        Threading::{GetCurrentProcess, TerminateProcess},
    },
};

/// The graphics card may take this long to hand over one picture.
const PIXELS: Duration = Duration::from_secs(2);
/// After the app is gone. Nothing is left to do then, so this is only for a
/// call into the graphics driver that hangs.
const LAST_MOMENT: Duration = Duration::from_secs(1);

pub(in crate::desktop_driver) fn run(arguments: &[OsString]) -> i32 {
    let desktop = screen::Live::new(Arc::new(Power::default()));
    start(arguments, (Arc::new(directory::Live), Rc::new(desktop)), display)
}

/// Where the answers about the window and the desktop come from.
type Outside = (Arc<dyn System>, Rc<dyn Desktop>);

/// Pictures of the area, from wherever.
trait Camera {
    /// See `World`.
    fn newest(&mut self) -> Result<Option<u64>>;
    fn copy(&mut self, row: &mut dyn FnMut(&[u8])) -> Result<()>;
}

fn start(
    arguments: &[OsString],
    outside: Outside,
    open: impl FnOnce(&Options, &Bell) -> Result<Box<dyn Camera>>,
) -> i32 {
    // Nothing from the screen may end up on stderr.
    std::panic::set_hook(Box::new(|_| {}));
    let Some(options) = Options::parse(arguments, std::process::id()) else {
        return USAGE;
    };
    let (Some((input, output)), Ok(parent)) = (pipes(), Parent::find()) else {
        return USAGE;
    };
    if !physical_pixels() {
        return SYSTEM;
    }
    let bell = Bell::default();
    let watching = [
        bell.when("stream-input", move || {
            // What it says does not matter, only that it ends.
            let _ = std::io::copy(&mut { input }, &mut std::io::sink());
        }),
        parent.is_none_or(|parent| bell.when("stream-parent", move || parent.wait())),
    ];
    if watching != [true; 2] {
        return SYSTEM;
    }
    stream(&options, output, &bell, outside, open).unwrap_or_else(|code| code)
}

fn stream(
    options: &Options,
    mut output: File,
    bell: &Bell,
    outside: Outside,
    open: impl FnOnce(&Options, &Bell) -> Result<Box<dyn Camera>>,
) -> Result<i32> {
    let target = &options.target;
    let _apartment = Apartment::enter().map_err(|_| SYSTEM)?;
    let (system, desktop) = outside;
    let window = Hwnd(target.hwnd as isize);
    let watched = Watched::new(system, Arc::new(surface::Live), desktop, window).ok_or(STOPPED)?;
    let (_, _, length) = target.bounds().map_err(|_| USAGE)?;
    let memory = Shared::new(&options.name, length).ok_or(SYSTEM)?;
    let mut writer = Writer::new(memory, target).ok_or(USAGE)?;
    let (now, look) = (now_ns(), watched.look());
    if look != writer.target() {
        return Err(STOPPED);
    }
    writer.window(look, now);
    let camera = open(options, bell)?;
    let ready = json!({"ready": true, "shm": options.name, "size": length, "width": target.width,
        "height": target.height, "pid": target.helper_pid, "display": 0, "fps": options.fps,
        "source": "windows.graphics.capture", "mode": "region", "window": target.hwnd, "capture_time": true});
    output.write_all(format!("{ready}\n").as_bytes()).map_err(|_| DONE)?;
    let mut world = Live {
        camera,
        watched,
        bell: bell.clone(),
        news: News::start(output, bell).ok_or(SYSTEM)?,
    };
    Ok(serve(&mut world, &mut writer, options.fps))
}

struct Live {
    camera: Box<dyn Camera>,
    watched: Watched,
    bell: Bell,
    news: News,
}

impl World for Live {
    fn now(&self) -> u64 {
        now_ns()
    }

    fn wait(&mut self, ns: u64) -> Result<()> {
        self.bell.wait(Duration::from_nanos(ns))
    }

    fn look(&mut self) -> super::Look {
        self.watched.look()
    }

    fn newest(&mut self) -> Result<Option<u64>> {
        self.camera.newest()
    }

    fn copy(&mut self, row: &mut dyn FnMut(&[u8])) -> Result<()> {
        self.camera.copy(row)
    }

    fn published(&mut self, sequence: u64) {
        self.news.tell(sequence);
    }
}

/// Wakes the stream: a picture arrived or the end has come.
#[derive(Clone, Default)]
struct Bell(Arc<(Mutex<Rung>, Condvar)>);

#[derive(Default)]
struct Rung {
    picture: bool,
    end: Option<i32>,
}

impl Bell {
    fn ring(&self, change: impl FnOnce(&mut Rung)) {
        let (rung, wake) = &*self.0;
        change(&mut rung.lock().unwrap_or_else(PoisonError::into_inner));
        wake.notify_all();
    }

    fn picture(&self) {
        self.ring(|rung| rung.picture = true);
    }

    /// The first reason counts.
    fn end(&self, code: i32) {
        self.ring(|rung| rung.end = rung.end.or(Some(code)));
    }

    fn wait(&self, time: Duration) -> Result<()> {
        let (rung, wake) = &*self.0;
        let guard = rung.lock().unwrap_or_else(PoisonError::into_inner);
        let quiet = |rung: &mut Rung| !rung.picture && rung.end.is_none();
        let (mut rung, _) = wake
            .wait_timeout_while(guard, time, quiet)
            .unwrap_or_else(PoisonError::into_inner);
        rung.picture = false;
        rung.end.map_or(Ok(()), Err)
    }

    /// Ends the stream once `gone` returns. `false` if there is no thread.
    fn when(&self, name: &str, gone: impl FnOnce() + Send + 'static) -> bool {
        let bell = self.clone();
        let watch = move || {
            gone();
            bell.end(DONE);
            std::thread::sleep(LAST_MOMENT);
            // SAFETY: ends this process only, without running any more code.
            unsafe { TerminateProcess(GetCurrentProcess(), DONE as u32) };
        };
        std::thread::Builder::new().name(name.into()).spawn(watch).is_ok()
    }
}

/// Writes the newest number to stdout, on a thread of its own: a reader that
/// is busy blocks this pipe and nothing else.
struct News(Arc<(Mutex<u64>, Condvar)>);

impl News {
    fn start(mut output: File, bell: &Bell) -> Option<Self> {
        let newest: Arc<(Mutex<u64>, Condvar)> = Arc::default();
        let (shared, bell) = (newest.clone(), bell.clone());
        let write = move || {
            let mut told = 0;
            loop {
                let (number, wake) = &*shared;
                let guard = number.lock().unwrap_or_else(PoisonError::into_inner);
                told = *wake
                    .wait_while(guard, |number| *number == told)
                    .unwrap_or_else(PoisonError::into_inner);
                if output.write_all(&told.to_le_bytes()).is_err() {
                    // Nobody reads any more.
                    return bell.end(DONE);
                }
            }
        };
        let thread = std::thread::Builder::new().name("stream-news".into()).spawn(write);
        thread.is_ok().then_some(Self(newest))
    }

    fn tell(&self, sequence: u64) {
        let (number, wake) = &*self.0;
        *number.lock().unwrap_or_else(PoisonError::into_inner) = sequence;
        wake.notify_one();
    }
}

/// New shared memory with a name, for this person's programs in this session.
/// Windows removes it with the last process that has it open.
struct Shared {
    view: NonNull<u8>,
    length: usize,
    /// The reader opens it by name, so it has to stay open.
    _section: OwnedHandle,
}

impl Shared {
    fn new(name: &str, length: usize) -> Option<Self> {
        let name: Vec<u16> = name.encode_utf16().chain([0]).collect();
        let size = u32::try_from(length).ok()?;
        // SAFETY: the name ends with a zero and outlives the call. Without a
        // file Windows gives memory that is all zero. The handle is owned
        // unless it is null.
        let (section, error) = unsafe {
            let section = CreateFileMappingW(INVALID_HANDLE_VALUE, null(), PAGE_READWRITE, 0, size, name.as_ptr());
            (section, GetLastError())
        };
        if section.is_null() {
            return None;
        }
        // SAFETY: a new handle that nobody else owns or closes.
        let section = unsafe { OwnedHandle::from_raw_handle(section) };
        // Somebody else made it. Nothing of the screen goes in there.
        if error == ERROR_ALREADY_EXISTS {
            return None;
        }
        // SAFETY: an open section of at least this length.
        let view = unsafe { MapViewOfFile(section.as_raw_handle(), FILE_MAP_WRITE, 0, 0, length) };
        Some(Self {
            view: NonNull::new(view.Value.cast())?,
            length,
            _section: section,
        })
    }

    /// Where the next `length` bytes are. A place outside the memory can only
    /// be a mistake in this program. Ending is the safe answer to that.
    fn at(&self, at: usize, length: usize) -> *mut u8 {
        assert!(at.checked_add(length).is_some_and(|end| end <= self.length));
        // SAFETY: inside the one mapped view, as just checked.
        unsafe { self.view.as_ptr().add(at) }
    }
}

impl Drop for Shared {
    fn drop(&mut self) {
        let view = MEMORY_MAPPED_VIEW_ADDRESS {
            Value: self.view.as_ptr().cast(),
        };
        // SAFETY: mapped by `new` and given back once.
        unsafe { UnmapViewOfFile(view) };
    }
}

impl Memory for Shared {
    fn store(&mut self, at: usize, value: u64) {
        assert!(at.is_multiple_of(8));
        let place = self.at(at, 8).cast::<u64>();
        // SAFETY: eight mapped, aligned bytes that this process only ever
        // writes from this thread. No reference to them exists.
        let place = unsafe { AtomicU64::from_ptr(place) };
        fence(Ordering::SeqCst);
        place.store(value.to_le(), Ordering::SeqCst);
        fence(Ordering::SeqCst);
    }

    fn bytes(&mut self, at: usize, bytes: &[u8]) {
        let place = self.at(at, bytes.len());
        // SAFETY: mapped bytes inside the view. The source is our own memory,
        // so they do not overlap. Readers copy and then check the counter.
        unsafe { place.copy_from_nonoverlapping(bytes.as_ptr(), bytes.len()) };
    }

    fn clear(&mut self, at: usize, length: usize) {
        let place = self.at(at, length);
        // SAFETY: mapped bytes inside the view.
        unsafe { place.write_bytes(0, length) };
    }
}

/// The real compositor. The fields are dropped from top to bottom.
struct Display {
    kept: Option<Frame>,
    capture: Capture,
    readback: Readback,
    device: Device,
    size: [u32; 2],
    /// The upper left pixel of the area on the display.
    corner: [u32; 2],
}

/// The display that shows the whole area, or `None`.
pub(in crate::desktop_driver) fn display_of(area: Rect) -> Option<(HMONITOR, Rect)> {
    let [width, height] = area.size()?.map(|side| (side / 2) as i32);
    let centre = POINT {
        x: area.left + width,
        y: area.top + height,
    };
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: plain values and one buffer that knows its own size.
    let (monitor, read) = unsafe {
        let monitor = MonitorFromPoint(centre, MONITOR_DEFAULTTONULL);
        (monitor, !monitor.is_null() && GetMonitorInfoW(monitor, &mut info) != 0)
    };
    let all = info.rcMonitor;
    let inside = area.left >= all.left && area.top >= all.top && area.right <= all.right && area.bottom <= all.bottom;
    let all = Rect {
        left: all.left,
        top: all.top,
        right: all.right,
        bottom: all.bottom,
    };
    (read && inside).then_some((HMONITOR(monitor), all))
}

fn display(options: &Options, bell: &Bell) -> Result<Box<dyn Camera>> {
    let area = options.area();
    let (monitor, all) = display_of(area).ok_or(USAGE)?;
    let device = Device::new().map_err(|_| SYSTEM)?;
    let item = display_item(monitor).map_err(|_| SYSTEM)?;
    let size = all.size().ok_or(SYSTEM)?;
    // Otherwise a pixel of the picture is not a pixel of the screen.
    if item_size(&item).map_err(|_| SYSTEM)? != Some(size) {
        return Err(SYSTEM);
    }
    let part = [options.target.width, options.target.height];
    let readback = Readback::new(&device, part).map_err(|_| SYSTEM)?;
    let (arrived, closed) = (bell.clone(), bell.clone());
    let events = Events {
        arrived: Box::new(move || arrived.picture()),
        closed: Box::new(move || closed.end(STOPPED)),
    };
    let capture = Capture::open(&device, &item, size, events).map_err(|_| SYSTEM)?;
    capture.run().map_err(|_| SYSTEM)?;
    let offset = |from: i32, to: i32| to.abs_diff(from);
    Ok(Box::new(Display {
        kept: None,
        capture,
        readback,
        device,
        size,
        corner: [offset(all.left, area.left), offset(all.top, area.top)],
    }))
}

impl Camera for Display {
    fn newest(&mut self) -> Result<Option<u64>> {
        let mut made = None;
        while let Some(frame) = self.capture.next().map_err(|_| STOPPED)? {
            // The display has another size now, so the area is somewhere else.
            if frame.size().map_err(|_| STOPPED)? != Some(self.size) {
                return Err(STOPPED);
            }
            made = Some(frame.time_ns().map_err(|_| STOPPED)?);
            self.kept = Some(frame);
        }
        Ok(made)
    }

    fn copy(&mut self, row: &mut dyn FnMut(&[u8])) -> Result<()> {
        let frame = self.kept.take().ok_or(STOPPED)?;
        self.readback
            .copy(&self.device, &frame, self.corner)
            .map_err(|_| STOPPED)?;
        let end = Instant::now() + PIXELS;
        loop {
            if let Some(mapped) = self.readback.map(&self.device).map_err(|_| STOPPED)? {
                mapped.rows().for_each(row);
                return Ok(());
            }
            if Instant::now() >= end {
                return Err(STOPPED);
            }
            std::thread::sleep(Duration::from_millis(1));
        }
    }
}

#[cfg(test)]
pub(in crate::desktop_driver) mod tests;
