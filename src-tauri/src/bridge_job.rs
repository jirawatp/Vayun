//! Bound a Windows demo or read-only bridge and its workers to this handle.
//! This does not restrict filesystem, network or screen access. Never put a task that can
//! launch the user's apps in this job, as closing it would also end those apps.
use std::io;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::process::Child;
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation, SetInformationJobObject,
    JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
};

/// Do not leave an unsupervised process behind if Windows rejects the job.
pub fn attach_or_stop(child: &mut Child) -> io::Result<OwnedHandle> {
    attach(child).inspect_err(|_| {
        let _ = child.kill();
        let _ = child.wait();
    })
}

/// For a second helper of the same owner: it ends with the first one.
#[cfg(feature = "native-runtime")]
pub fn join_or_stop(job: &OwnedHandle, child: &mut Child) -> io::Result<()> {
    // SAFETY: both handles are borrowed and alive for the call.
    if unsafe { AssignProcessToJobObject(job.as_raw_handle(), child.as_raw_handle()) } != 0 {
        return Ok(());
    }
    let error = io::Error::last_os_error();
    let _ = child.kill();
    let _ = child.wait();
    Err(error)
}

fn attach(child: &Child) -> io::Result<OwnedHandle> {
    // SAFETY: null name and attributes create a new unnamed, non-inheritable job.
    let raw = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
    if raw.is_null() {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: the successful call above transferred a unique, valid handle to us.
    let job = unsafe { OwnedHandle::from_raw_handle(raw) };
    let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
    limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
    // SAFETY: both handles are alive, and the buffer and size match the information class.
    unsafe {
        if SetInformationJobObject(
            job.as_raw_handle(),
            JobObjectExtendedLimitInformation,
            std::ptr::from_ref(&limits).cast(),
            std::mem::size_of_val(&limits) as u32,
        ) == 0
            || AssignProcessToJobObject(job.as_raw_handle(), child.as_raw_handle()) == 0
        {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(job)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};

    #[test]
    fn closing_the_only_job_handle_ends_the_child_even_if_its_input_is_still_open() {
        let mut child = Command::new(std::env::var_os("COMSPEC").unwrap())
            .args(["/d", "/q", "/c", "set /p line="])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        let input = child.stdin.take().unwrap();
        let job = attach(&child).unwrap();
        assert!(child.try_wait().unwrap().is_none());
        drop(job);
        let deadline = Instant::now() + Duration::from_secs(5);
        while child.try_wait().unwrap().is_none() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
        let stopped = child.try_wait().unwrap().is_some();
        drop(input);
        child.wait().unwrap();
        assert!(stopped);
    }
}
