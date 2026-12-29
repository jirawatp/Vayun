//! The socket to the app, with a wait that has an end: bytes from the app, a moment, or a ring from the other
//! thread. So one thread can read the app and keep the limits, without a look at the clock in between.
use std::io;
use std::net::{Shutdown, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

pub(super) struct Line {
    pub(super) stream: TcpStream,
    bell: system::Bell,
    closed: AtomicBool,
}

impl Line {
    pub(super) fn new(stream: TcpStream) -> io::Result<Self> {
        Ok(Self {
            stream,
            bell: system::Bell::new()?,
            closed: AtomicBool::new(false),
        })
    }

    /// Makes `read` ask again how long it may wait. A ring before the wait begins is not lost.
    pub(super) fn ring(&self) {
        self.bell.ring();
    }

    /// Ends the connection for both sides and for a `read` that waits.
    pub(super) fn close(&self) {
        self.closed.store(true, Ordering::Release);
        let _ = self.stream.shutdown(Shutdown::Both);
        self.ring();
    }

    /// The next bytes, or none at the end. `until` says when to ask it again, and an error from it ends the wait.
    pub(super) fn read(
        &self,
        bytes: &mut [u8],
        mut until: impl FnMut() -> io::Result<Option<Instant>>,
    ) -> io::Result<usize> {
        system::read(&self.stream, &self.bell, bytes, || {
            let until = until()?;
            if self.closed.load(Ordering::Acquire) {
                return Err(io::ErrorKind::ConnectionAborted.into());
            }
            Ok(until.map(|at| at.saturating_duration_since(Instant::now())))
        })
    }
}

/// Whole milliseconds, rounded up, so that a wait does not end just before its moment and starts over.
fn milliseconds(wait: Duration) -> u32 {
    u32::try_from(wait.as_nanos().div_ceil(1_000_000))
        .unwrap_or(u32::MAX)
        .min(i32::MAX as u32)
}

#[cfg(windows)]
mod system {
    use super::*;
    use std::os::windows::io::{AsRawHandle, AsRawSocket, FromRawHandle, OwnedHandle};
    use std::ptr::{null, null_mut};
    use windows_sys::Win32::{
        Networking::WinSock::{
            WSAGetLastError, WSAGetOverlappedResult, WSARecv, SOCKET, WSABUF, WSA_IO_INCOMPLETE, WSA_IO_PENDING,
        },
        System::{
            Threading::{CreateEventW, SetEvent, WaitForSingleObject, INFINITE},
            IO::{CancelIoEx, OVERLAPPED},
        },
    };

    /// One event for both: the system sets it when bytes have come, `ring` when somebody asks for a look. A wait
    /// takes it back, and what has happened is looked up after that, so neither can hide the other.
    pub(super) struct Bell(OwnedHandle);

    impl Bell {
        pub(super) fn new() -> io::Result<Self> {
            // SAFETY: no pointers. The handle is owned unless the call failed.
            unsafe {
                let event = CreateEventW(null(), 0, 0, null());
                if event.is_null() {
                    return Err(io::Error::last_os_error());
                }
                Ok(Self(OwnedHandle::from_raw_handle(event)))
            }
        }

        pub(super) fn ring(&self) {
            // SAFETY: a live event of this value.
            unsafe { SetEvent(self.0.as_raw_handle()) };
        }

        fn wait(&self, milliseconds: u32) {
            // SAFETY: a live event of this value.
            unsafe { WaitForSingleObject(self.0.as_raw_handle(), milliseconds) };
        }
    }

    /// A receive that the system may still write to. It is over before this value is gone.
    struct Receive<'a> {
        socket: SOCKET,
        bell: &'a Bell,
        state: *mut OVERLAPPED,
        over: bool,
    }

    impl Receive<'_> {
        /// The number of bytes, or none while it still waits.
        fn result(&mut self) -> io::Result<Option<usize>> {
            let (mut count, mut flags) = (0, 0);
            // SAFETY: the state lives as long as this value. Nothing waits here.
            let done = unsafe { WSAGetOverlappedResult(self.socket, self.state, &mut count, 0, &mut flags) };
            // SAFETY: reads the error of the call above, on the same thread.
            let error = if done == 0 { unsafe { WSAGetLastError() } } else { 0 };
            if error == WSA_IO_INCOMPLETE {
                return Ok(None);
            }
            self.over = true;
            if error == 0 {
                Ok(Some(count as usize))
            } else {
                Err(io::Error::from_raw_os_error(error))
            }
        }
    }

    impl Drop for Receive<'_> {
        fn drop(&mut self) {
            if self.over {
                return;
            }
            // SAFETY: the socket and the state are live. This only asks. The loop below waits for the end.
            unsafe { CancelIoEx(self.socket as _, self.state) };
            while matches!(self.result(), Ok(None)) {
                self.bell.wait(INFINITE);
            }
        }
    }

    pub(super) fn read(
        stream: &TcpStream,
        bell: &Bell,
        bytes: &mut [u8],
        mut wait: impl FnMut() -> io::Result<Option<Duration>>,
    ) -> io::Result<usize> {
        let socket = stream.as_raw_socket() as SOCKET;
        let mut state = OVERLAPPED {
            hEvent: bell.0.as_raw_handle(),
            ..Default::default()
        };
        // From here on only this pointer is used: the system writes through it as well.
        let state = &raw mut state;
        let buffer = WSABUF {
            len: u32::try_from(bytes.len()).unwrap_or(u32::MAX),
            buf: bytes.as_mut_ptr(),
        };
        let mut flags = 0;
        // SAFETY: `bytes` and the state outlive the receive, which `Receive` ends before this function returns.
        // Winsock copies the description of the buffer before it returns.
        let started = unsafe { WSARecv(socket, &buffer, 1, null_mut(), &mut flags, state, None) };
        // SAFETY: reads the error of the call above, on the same thread.
        if started != 0 && unsafe { WSAGetLastError() } != WSA_IO_PENDING {
            return Err(io::Error::last_os_error());
        }
        let mut receive = Receive {
            socket,
            bell,
            state,
            over: false,
        };
        loop {
            if let Some(count) = receive.result()? {
                return Ok(count);
            }
            let limit = wait()?.map_or(INFINITE, milliseconds);
            bell.wait(limit);
        }
    }
}

#[cfg(unix)]
mod system {
    use super::*;
    use std::io::{Read, Write};
    use std::os::fd::AsRawFd;
    use std::os::unix::net::UnixStream;

    /// A byte from one end to the other. One that is still there is as good as two.
    pub(super) struct Bell(UnixStream, UnixStream);

    impl Bell {
        pub(super) fn new() -> io::Result<Self> {
            let (near, far) = UnixStream::pair()?;
            near.set_nonblocking(true)?;
            far.set_nonblocking(true)?;
            Ok(Self(near, far))
        }

        pub(super) fn ring(&self) {
            let _ = (&self.0).write(&[0]);
        }
    }

    pub(super) fn read(
        stream: &TcpStream,
        bell: &Bell,
        bytes: &mut [u8],
        mut wait: impl FnMut() -> io::Result<Option<Duration>>,
    ) -> io::Result<usize> {
        loop {
            // What has come already goes before a look at the clock, as on Windows.
            // SAFETY: the buffer lives through the call, which writes no more than its length.
            let count = unsafe {
                libc::recv(
                    stream.as_raw_fd(),
                    bytes.as_mut_ptr().cast(),
                    bytes.len(),
                    libc::MSG_DONTWAIT,
                )
            };
            if let Ok(count) = usize::try_from(count) {
                return Ok(count);
            }
            let error = io::Error::last_os_error();
            match error.kind() {
                io::ErrorKind::Interrupted => continue,
                io::ErrorKind::WouldBlock => {}
                _ => return Err(error),
            }
            let limit = wait()?.map_or(-1, |wait| milliseconds(wait) as i32);
            let ask = |fd| libc::pollfd {
                fd,
                events: libc::POLLIN,
                revents: 0,
            };
            let mut ready = [ask(stream.as_raw_fd()), ask(bell.1.as_raw_fd())];
            // SAFETY: two entries that live through the call, for two open files.
            if unsafe { libc::poll(ready.as_mut_ptr(), 2, limit) } < 0 {
                let error = io::Error::last_os_error();
                if error.kind() != io::ErrorKind::Interrupted {
                    return Err(error);
                }
                continue;
            }
            if ready[1].revents != 0 {
                let _ = (&bell.1).read(&mut [0; 64]);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::net::{Ipv4Addr, TcpListener};

    fn pair() -> (Line, TcpStream) {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let line = Line::new(TcpStream::connect(listener.local_addr().unwrap()).unwrap()).unwrap();
        (line, listener.accept().unwrap().0)
    }

    const LONG: Duration = Duration::from_secs(20);

    #[test]
    fn bytes_that_are_there_come_before_a_look_at_the_clock() {
        let (line, mut peer) = pair();
        let mut bytes = [0; 8];
        let late = || Err(io::ErrorKind::TimedOut.into());
        peer.write_all(b"one").unwrap();
        assert_eq!(line.stream.peek(&mut bytes).unwrap(), 3);
        assert_eq!(line.read(&mut bytes, late).unwrap(), 3);
        assert_eq!(&bytes[..3], b"one");
        drop(peer);
        assert_eq!(line.stream.peek(&mut bytes).unwrap(), 0);
        assert_eq!(line.read(&mut bytes, late).unwrap(), 0);
    }

    #[test]
    fn a_wait_ends_at_its_moment_and_loses_no_byte() {
        let (line, mut peer) = pair();
        let mut bytes = [0; 8];
        for wait in [0, 1, 40] {
            let at = Instant::now() + Duration::from_millis(wait);
            let mut looks = 0;
            let end = line.read(&mut bytes, || {
                looks += 1;
                if Instant::now() >= at {
                    return Err(io::ErrorKind::TimedOut.into());
                }
                Ok(Some(at))
            });
            assert_eq!(end.unwrap_err().kind(), io::ErrorKind::TimedOut);
            assert!(Instant::now() >= at && looks <= 3, "{looks}");
        }
        // The receive that was given up takes nothing with it.
        peer.write_all(b"two").unwrap();
        assert_eq!(line.read(&mut bytes, || Ok(None)).unwrap(), 3);
        assert_eq!(&bytes[..3], b"two");
    }

    #[test]
    fn a_ring_between_the_look_and_the_wait_is_not_lost() {
        let (line, _peer) = pair();
        let mut looks = 0;
        let end = line.read(&mut [0; 8], || {
            looks += 1;
            line.ring();
            if looks == 5 {
                return Err(io::ErrorKind::Interrupted.into());
            }
            Ok(Some(Instant::now() + LONG))
        });
        assert_eq!(end.unwrap_err().kind(), io::ErrorKind::Interrupted);
        // One that nobody waited for costs one look later on and is no answer.
        line.ring();
        let mut looks = 0;
        let quiet = Instant::now() + Duration::from_millis(40);
        let end = line.read(&mut [0; 8], || {
            looks += 1;
            if Instant::now() >= quiet {
                return Err(io::ErrorKind::TimedOut.into());
            }
            Ok(Some(quiet))
        });
        assert_eq!(end.unwrap_err().kind(), io::ErrorKind::TimedOut);
        assert!(looks <= 4, "{looks}");
    }

    #[test]
    fn closing_ends_a_read_that_waits_and_every_later_one() {
        let (line, _peer) = pair();
        std::thread::scope(|scope| {
            let (tx, waits) = std::sync::mpsc::channel();
            let line = &line;
            let read = scope.spawn(move || {
                line.read(&mut [0; 8], || {
                    let _ = tx.send(());
                    Ok(None)
                })
            });
            waits.recv().unwrap();
            line.close();
            assert!(!matches!(read.join().unwrap(), Ok(1..)));
        });
        assert!(!matches!(line.read(&mut [0; 8], || Ok(None)), Ok(1..)));
    }

    #[test]
    fn a_wait_is_never_cut_short() {
        for (wait, whole) in [(0, 0), (1, 1), (999_999, 1), (1_000_000, 1), (1_000_001, 2)] {
            assert_eq!(milliseconds(Duration::from_nanos(wait)), whole);
        }
        assert_eq!(milliseconds(Duration::MAX), i32::MAX as u32);
    }
}
