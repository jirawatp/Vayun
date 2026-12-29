//! Run one offline check or build inside a Windows job, without enrolling the shell.
//! At the checkout root: vayun-guard [--idle] [--compile] [--suite NAME] [--timeout SECONDS] -- ABSOLUTE.exe [ARGS...]
//! The guard never evaluates command strings. Do not use this for tasks that open the user's apps.

#[cfg(windows)]
fn main() {
    std::process::exit(guard::run());
}

#[cfg(not(windows))]
fn main() {
    eprintln!("vayun-guard requires Windows.");
    std::process::exit(125);
}

#[cfg(windows)]
mod guard {
    use std::ffi::{OsStr, OsString};
    use std::fs::{self, File, OpenOptions};
    use std::io::{self, Write};
    use std::mem::{size_of, size_of_val};
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use std::path::{Path, PathBuf};
    use std::ptr::{from_ref, null, null_mut};
    use std::sync::{mpsc, Arc};
    use std::time::{Duration, Instant};
    use windows_sys::Win32::Foundation::{
        DuplicateHandle, DUPLICATE_SAME_ACCESS, HANDLE, SYSTEMTIME, WAIT_OBJECT_0, WAIT_TIMEOUT,
    };
    use windows_sys::Win32::System::JobObjects::*;
    use windows_sys::Win32::System::ProcessStatus::{GetPerformanceInfo, PERFORMANCE_INFORMATION};
    use windows_sys::Win32::System::SystemInformation::GetLocalTime;
    use windows_sys::Win32::System::Threading::*;

    const MIB: usize = 1 << 20;
    /// Tests, measurements and everything else.
    const CHECK: Limits = Limits {
        memory: 1920 * MIB,
        seconds: 900,
        cpu: 1000,
        jobs: "1",
    };
    /// Only for `--compile`: rustc alone needs about 3.5 GiB for this app. The owner of the PC
    /// lifted the CPU limit for it. The priority stays below normal.
    const COMPILE: Limits = Limits {
        memory: 6144 * MIB,
        seconds: 3600,
        cpu: 10_000,
        jobs: "4",
    };
    const PROCESSES: u32 = 32;
    const CPU_FLAGS: u32 =
        JOB_OBJECT_CPU_RATE_CONTROL_ENABLE | JOB_OBJECT_CPU_RATE_CONTROL_HARD_CAP;
    const JOB_FLAGS: u32 = JOB_OBJECT_LIMIT_ACTIVE_PROCESS
        | JOB_OBJECT_LIMIT_JOB_MEMORY
        | JOB_OBJECT_LIMIT_PRIORITY_CLASS
        | JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
    const SAMPLE: Duration = Duration::from_secs(5);
    const STOPPED: i32 = 124;
    const FAILED: i32 = 125;

    /// The CPU, process and priority limits are the same for every job.
    #[derive(Clone, Copy, Debug, PartialEq)]
    struct Limits {
        memory: usize,
        seconds: u64,
        /// Hundredths of one percent of all processors.
        cpu: u32,
        /// How many compilers Cargo runs together. They share the memory.
        jobs: &'static str,
    }

    struct Options {
        idle: bool,
        limits: Limits,
        suite: String,
        timeout: Duration,
        program: PathBuf,
        args: Vec<OsString>,
    }

    impl Options {
        fn parse(mut items: impl Iterator<Item = OsString>) -> Option<Self> {
            let mut idle = false;
            let mut compile = false;
            let mut suite = None;
            let mut seconds = None;
            loop {
                match items.next()?.to_str()? {
                    "--" => break,
                    "--idle" if !idle => idle = true,
                    "--compile" if !compile => compile = true,
                    "--suite" if suite.is_none() => {
                        let name = items.next()?.into_string().ok()?;
                        if !(1..=32).contains(&name.len())
                            || !name.as_bytes()[0].is_ascii_alphabetic()
                            || !name
                                .bytes()
                                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
                        {
                            return None;
                        }
                        suite = Some(name);
                    }
                    "--timeout" if seconds.is_none() => {
                        seconds = Some(items.next()?.to_str()?.parse::<u64>().ok()?);
                    }
                    _ => return None,
                }
            }
            let limits = if compile { COMPILE } else { CHECK };
            let seconds = seconds.unwrap_or(limits.seconds);
            if !(1..=limits.seconds).contains(&seconds) {
                return None;
            }
            let program = PathBuf::from(items.next()?);
            if !program.is_absolute() || !program.extension()?.eq_ignore_ascii_case("exe") {
                return None;
            }
            let args: Vec<_> = items.collect();
            let name = program.file_name()?;
            if name.eq_ignore_ascii_case("cmd.exe") {
                return None;
            }
            if name.eq_ignore_ascii_case("pwsh.exe") || name.eq_ignore_ascii_case("powershell.exe")
            {
                let [profile, mode, flag, script, ..] = args.as_slice() else {
                    return None;
                };
                if !profile.eq_ignore_ascii_case("-NoProfile")
                    || !mode.eq_ignore_ascii_case("-NonInteractive")
                    || !flag.eq_ignore_ascii_case("-File")
                    || !Path::new(script).extension()?.eq_ignore_ascii_case("ps1")
                {
                    return None;
                }
                if compile && !builds(Path::new(script), &args[4..]) {
                    return None;
                }
            } else if compile && !(name.eq_ignore_ascii_case("cargo.exe") && compiles(&args)) {
                return None;
            }
            Some(Self {
                idle,
                limits,
                suite: suite.unwrap_or_else(|| "check".into()),
                timeout: Duration::from_secs(seconds),
                program,
                args,
            })
        }
    }

    /// The larger limits are for the compiler, never for a test or a measurement. Cargo starts what
    /// it built in `run`, and in `test` and `bench` unless it is told not to.
    fn compiles(args: &[OsString]) -> bool {
        let mut own = args.iter().take_while(|arg| *arg != "--");
        match own.next().and_then(|command| command.to_str()) {
            Some("build" | "check" | "clippy") => true,
            Some("test" | "bench") => own.any(|arg| arg == "--no-run"),
            _ => false,
        }
    }

    /// A build script of this checkout, and not the switch that starts the finished installer.
    /// PowerShell takes the start of a switch for the whole, and four kinds of dash.
    fn builds(script: &Path, args: &[OsString]) -> bool {
        let named = script
            .file_name()
            .and_then(OsStr::to_str)
            .is_some_and(|name| name.to_ascii_lowercase().starts_with("build-"));
        let installs = args.iter().any(|arg| {
            arg.to_string_lossy()
                .strip_prefix(['-', '\u{2013}', '\u{2014}', '\u{2015}'])
                .is_some_and(|switch| switch.starts_with(['i', 'I']))
        });
        named && script.parent() == Some(Path::new("scripts")) && !installs
    }

    fn checked(value: i32) -> io::Result<()> {
        if value == 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(())
        }
    }

    struct Job {
        handle: OwnedHandle,
        limits: Limits,
    }

    impl Job {
        fn handle(&self) -> HANDLE {
            self.handle.as_raw_handle()
        }

        fn new(limits: Limits) -> io::Result<Self> {
            // SAFETY: unnamed job with default security and no inheritable handle.
            let handle = unsafe { CreateJobObjectW(null(), null()) };
            if handle.is_null() {
                return Err(io::Error::last_os_error());
            }
            // SAFETY: the successful API call transferred ownership of this handle.
            let job = Self {
                handle: unsafe { OwnedHandle::from_raw_handle(handle) },
                limits,
            };
            let extended = JOBOBJECT_EXTENDED_LIMIT_INFORMATION {
                BasicLimitInformation: JOBOBJECT_BASIC_LIMIT_INFORMATION {
                    LimitFlags: JOB_FLAGS,
                    ActiveProcessLimit: PROCESSES,
                    PriorityClass: BELOW_NORMAL_PRIORITY_CLASS,
                    ..Default::default()
                },
                JobMemoryLimit: limits.memory,
                ..Default::default()
            };
            let cpu = JOBOBJECT_CPU_RATE_CONTROL_INFORMATION {
                ControlFlags: CPU_FLAGS,
                Anonymous: JOBOBJECT_CPU_RATE_CONTROL_INFORMATION_0 {
                    CpuRate: limits.cpu,
                },
            };
            // SAFETY: the job is live. Both buffers match their respective classes.
            unsafe {
                checked(SetInformationJobObject(
                    handle,
                    JobObjectExtendedLimitInformation,
                    from_ref(&extended).cast(),
                    size_of_val(&extended) as u32,
                ))?;
                checked(SetInformationJobObject(
                    handle,
                    JobObjectCpuRateControlInformation,
                    from_ref(&cpu).cast(),
                    size_of_val(&cpu) as u32,
                ))?;
            }
            job.verify()?;
            Ok(job)
        }

        // SAFETY: T must be the native output buffer for class.
        unsafe fn query<T: Default>(&self, class: JOBOBJECTINFOCLASS) -> io::Result<T> {
            let mut info = T::default();
            checked(unsafe {
                QueryInformationJobObject(
                    self.handle(),
                    class,
                    std::ptr::from_mut(&mut info).cast(),
                    size_of::<T>() as u32,
                    null_mut(),
                )
            })?;
            Ok(info)
        }

        fn limits(&self) -> io::Result<JOBOBJECT_EXTENDED_LIMIT_INFORMATION> {
            // SAFETY: the return type is the extended limits structure.
            unsafe { self.query(JobObjectExtendedLimitInformation) }
        }

        /// Hundredths of one percent of all processors, as Windows applies it.
        fn cpu_rate(&self) -> io::Result<u32> {
            // SAFETY: this class returns CPU rate information. Hard-cap mode
            // selects CpuRate in the anonymous union.
            unsafe {
                let cpu: JOBOBJECT_CPU_RATE_CONTROL_INFORMATION =
                    self.query(JobObjectCpuRateControlInformation)?;
                if cpu.ControlFlags != CPU_FLAGS {
                    return Err(io::Error::other("Windows did not apply the CPU limit"));
                }
                Ok(cpu.Anonymous.CpuRate)
            }
        }

        fn accounting(&self) -> io::Result<JOBOBJECT_BASIC_ACCOUNTING_INFORMATION> {
            // SAFETY: the return type is the basic accounting structure.
            unsafe { self.query(JobObjectBasicAccountingInformation) }
        }

        fn verify(&self) -> io::Result<()> {
            let limits = self.limits()?;
            let basic = limits.BasicLimitInformation;
            if basic.LimitFlags & JOB_FLAGS != JOB_FLAGS
                || basic.LimitFlags
                    & (JOB_OBJECT_LIMIT_BREAKAWAY_OK | JOB_OBJECT_LIMIT_SILENT_BREAKAWAY_OK)
                    != 0
                || basic.PriorityClass != BELOW_NORMAL_PRIORITY_CLASS
                || basic.ActiveProcessLimit != PROCESSES
                || limits.JobMemoryLimit != self.limits.memory
                || self.cpu_rate()? != self.limits.cpu
            {
                return Err(io::Error::other(
                    "Windows did not apply the requested job limits",
                ));
            }
            Ok(())
        }

        fn contains(&self, process: HANDLE) -> io::Result<bool> {
            let mut member = 0;
            // SAFETY: both handles are live, and member receives a BOOL.
            checked(unsafe { IsProcessInJob(process, self.handle(), &mut member) })?;
            Ok(member != 0)
        }

        fn stop(&self) {
            // SAFETY: only descendants of this private job are terminated.
            // KILL_ON_JOB_CLOSE also covers interruption and errors during startup.
            unsafe { TerminateJobObject(self.handle(), STOPPED as u32) };
        }
    }

    // Quote each argument for the Windows CRT, including empty arguments,
    // literal quotes and trailing backslashes. No interpreter parses this line.
    fn command_line(program: &OsStr, args: &[OsString]) -> io::Result<Vec<u16>> {
        const QUOTE: u16 = b'"' as u16;
        const SLASH: u16 = b'\\' as u16;
        let mut result = Vec::new();
        for arg in std::iter::once(program).chain(args.iter().map(OsString::as_os_str)) {
            if !result.is_empty() {
                result.push(b' ' as u16);
            }
            result.push(QUOTE);
            let mut slashes = 0;
            for unit in arg.encode_wide() {
                if unit == 0 {
                    return Err(io::Error::other("invalid argument"));
                }
                if unit == QUOTE {
                    result.extend(std::iter::repeat_n(SLASH, slashes + 1));
                }
                slashes = if unit == SLASH { slashes + 1 } else { 0 };
                result.push(unit);
            }
            result.extend(std::iter::repeat_n(SLASH, slashes));
            result.push(QUOTE);
        }
        result.push(0);
        if result.len() > 32767 {
            return Err(io::Error::other("command line too long"));
        }
        Ok(result)
    }

    fn inherited(file: &impl AsRawHandle) -> io::Result<OwnedHandle> {
        let mut copy = null_mut();
        // SAFETY: both pseudo-handles denote this process. The source stays
        // open, and only the new duplicate is inheritable.
        unsafe {
            let this = GetCurrentProcess();
            checked(DuplicateHandle(
                this,
                file.as_raw_handle(),
                this,
                &mut copy,
                0,
                1,
                DUPLICATE_SAME_ACCESS,
            ))?;
            Ok(OwnedHandle::from_raw_handle(copy))
        }
    }

    struct Child {
        process: OwnedHandle,
        thread: OwnedHandle,
    }

    impl Child {
        fn suspended(job: &Job, options: &Options) -> io::Result<Self> {
            let app = options.program.as_os_str();
            let executable: Vec<_> = app.encode_wide().chain([0]).collect();
            let mut command = command_line(app, &options.args)?;
            let input = inherited(&File::open("NUL")?)?;
            let output = inherited(&io::stdout())?;
            let error = inherited(&io::stderr())?;
            let handles = [
                input.as_raw_handle(),
                output.as_raw_handle(),
                error.as_raw_handle(),
            ];
            let jobs = [job.handle()];
            let mut size = 0;
            // SAFETY: a null list requests the exact buffer length for two entries.
            unsafe { InitializeProcThreadAttributeList(null_mut(), 2, 0, &mut size) };
            if size == 0 || size > 64 * 1024 {
                return Err(io::Error::other("unable to size process attributes"));
            }
            let mut buffer = vec![0usize; size.div_ceil(size_of::<usize>())];
            let list = buffer.as_mut_ptr().cast();
            // SAFETY: the aligned allocation is large enough, and remains
            // live until DeleteProcThreadAttributeList below.
            checked(unsafe { InitializeProcThreadAttributeList(list, 2, 0, &mut size) })?;
            let mut process = PROCESS_INFORMATION::default();
            let mut create = || -> io::Result<()> {
                let mut flags =
                    CREATE_SUSPENDED | EXTENDED_STARTUPINFO_PRESENT | BELOW_NORMAL_PRIORITY_CLASS;
                // SAFETY: ask only whether a console is already attached.
                if unsafe { windows_sys::Win32::System::Console::GetConsoleWindow() }.is_null() {
                    flags |= CREATE_NO_WINDOW;
                }
                // Atomic job assignment prevents an orphan if the guard ends
                // inside CreateProcessW. Only the three IO copies are inherited.
                for (key, values) in [
                    (PROC_THREAD_ATTRIBUTE_JOB_LIST, jobs.as_slice()),
                    (PROC_THREAD_ATTRIBUTE_HANDLE_LIST, handles.as_slice()),
                ] {
                    // SAFETY: both arrays and their handles outlive this attribute list.
                    checked(unsafe {
                        UpdateProcThreadAttribute(
                            list,
                            0,
                            key as usize,
                            values.as_ptr().cast(),
                            size_of_val(values),
                            null_mut(),
                            null(),
                        )
                    })?;
                }
                let startup = STARTUPINFOEXW {
                    StartupInfo: STARTUPINFOW {
                        cb: size_of::<STARTUPINFOEXW>() as u32,
                        dwFlags: STARTF_USESTDHANDLES,
                        hStdInput: handles[0],
                        hStdOutput: handles[1],
                        hStdError: handles[2],
                        ..Default::default()
                    },
                    lpAttributeList: list,
                };
                // SAFETY: both strings are terminated, command is writable,
                // and EXTENDED_STARTUPINFO_PRESENT selects the full structure.
                checked(unsafe {
                    CreateProcessW(
                        executable.as_ptr(),
                        command.as_mut_ptr(),
                        null(),
                        null(),
                        1,
                        flags,
                        null(),
                        null(),
                        from_ref(&startup).cast(),
                        &mut process,
                    )
                })
            };
            let result = create();
            // SAFETY: initialized successfully, no pending calls, buffer still alive.
            unsafe { DeleteProcThreadAttributeList(list) };
            result?;
            // SAFETY: a successful creation transfers two distinct handles.
            let child = unsafe {
                Child {
                    process: OwnedHandle::from_raw_handle(process.hProcess),
                    thread: OwnedHandle::from_raw_handle(process.hThread),
                }
            };
            if !matches!(job.contains(child.process.as_raw_handle()), Ok(true)) {
                // SAFETY: even a failed membership check must leave no suspended process.
                unsafe { TerminateProcess(child.process.as_raw_handle(), FAILED as u32) };
                return Err(io::Error::other("child was not confirmed inside the job"));
            }
            Ok(child)
        }

        fn resume(&self) -> io::Result<()> {
            // SAFETY: this is the primary thread of our suspended, assigned process.
            if unsafe { ResumeThread(self.thread.as_raw_handle()) } != 1 {
                return Err(io::Error::other("unable to start the assigned process"));
            }
            Ok(())
        }

        fn wait(&self, duration: Duration) -> io::Result<Option<i32>> {
            let handle = self.process.as_raw_handle();
            // SAFETY: the process handle remains live. Poll at most once per
            // sample interval and preserve all bits of the child's exit status.
            match unsafe { WaitForSingleObject(handle, duration.as_millis() as u32) } {
                WAIT_TIMEOUT => Ok(None),
                WAIT_OBJECT_0 => {
                    let mut status = 0;
                    // SAFETY: status is writable and the process has ended.
                    checked(unsafe { GetExitCodeProcess(handle, &mut status) })?;
                    Ok(Some(status as i32))
                }
                _ => Err(io::Error::last_os_error()),
            }
        }
    }

    fn pressure(perf: &PERFORMANCE_INFORMATION, idle: bool) -> Option<&'static str> {
        let bytes = |pages: usize| pages as u128 * perf.PageSize as u128;
        let gib = (1024 * MIB) as u128;
        let free_floor = if idle { 12 * gib } else { 2 * gib };
        let commit_floor = if idle { 12 * gib } else { 3 * gib };
        if perf.PhysicalAvailable > perf.PhysicalTotal || bytes(perf.PhysicalAvailable) < free_floor
        {
            return Some("insufficient available physical memory");
        }
        if bytes(perf.CommitLimit.saturating_sub(perf.CommitTotal)) < commit_floor
            || perf.CommitTotal as u128 * 100 >= perf.CommitLimit as u128 * 85
        {
            return Some("insufficient commit headroom");
        }
        if idle && perf.PhysicalAvailable as u128 * 100 <= perf.PhysicalTotal as u128 * 30 {
            return Some("physical memory load is at least 70%");
        }
        None
    }

    const HEADER: &str = concat!(
        "local_time,suite,state,elapsed_s,job_processes,job_cpu_s,job_peak_mib,",
        "free_mib,commit_mib,limit_mib,system_processes,system_threads,system_handles"
    );

    struct Monitor {
        job: Arc<Job>,
        options: Arc<Options>,
        started: Instant,
        log: File,
    }

    impl Monitor {
        fn new(options: Options) -> io::Result<Self> {
            let job = Arc::new(Job::new(options.limits)?);
            if !Path::new("src-tauri/Cargo.toml").is_file()
                || !Path::new("native/guard/Cargo.toml").is_file()
            {
                return Err(io::Error::other("run the guard at the checkout root"));
            }
            fs::create_dir_all("build")?;
            let path = Path::new("build/windows-test-resources.csv");
            if path.try_exists()? && path.metadata()?.len() >= 512 * 1024 {
                fs::rename(path, path.with_extension("previous.csv"))?;
            }
            let mut log = OpenOptions::new().create(true).append(true).open(path)?;
            if log.metadata()?.len() == 0 {
                writeln!(log, "{HEADER}")?;
            }
            Ok(Self {
                job,
                options: Arc::new(options),
                started: Instant::now(),
                log,
            })
        }

        fn wait_interval(&self) -> Duration {
            self.options
                .timeout
                .saturating_sub(self.started.elapsed())
                .min(SAMPLE)
        }

        fn sample(&mut self, state: &str, preflight: bool) -> io::Result<bool> {
            let mut perf = PERFORMANCE_INFORMATION::default();
            let mut now = SYSTEMTIME::default();
            // SAFETY: these are the output buffers required by both APIs.
            unsafe {
                checked(GetPerformanceInfo(
                    &mut perf,
                    size_of::<PERFORMANCE_INFORMATION>() as u32,
                ))?;
                GetLocalTime(&mut now);
            }
            let elapsed = self.started.elapsed();
            let reason = if elapsed >= self.options.timeout {
                Some("time limit reached")
            } else {
                pressure(&perf, preflight && self.options.idle)
            };
            let stats = self.job.accounting()?;
            let peak = self.job.limits()?.PeakJobMemoryUsed as f64 / MIB as f64;
            let cpu = (stats.TotalUserTime + stats.TotalKernelTime) as f64 / 10_000_000.0;
            let state = if let Some(why) = reason {
                self.job.stop();
                eprintln!("Windows job stopped: {why}.");
                "stopped"
            } else {
                state
            };
            let mib = |pages: usize| pages.saturating_mul(perf.PageSize) / MIB;
            writeln!(
                self.log,
                "{:04}-{:02}-{:02}T{:02}:{:02}:{:02},{},{state},{:.1},{},{cpu:.2},{peak:.1},{},{},{},{},{},{}",
                now.wYear,
                now.wMonth,
                now.wDay,
                now.wHour,
                now.wMinute,
                now.wSecond,
                self.options.suite,
                elapsed.as_secs_f64(),
                stats.ActiveProcesses,
                mib(perf.PhysicalAvailable),
                mib(perf.CommitTotal),
                mib(perf.CommitLimit),
                perf.ProcessCount,
                perf.ThreadCount,
                perf.HandleCount,
            )?;
            if matches!(state, "passed" | "failed" | "stopped") {
                eprintln!(
                    "Windows job {state}: {:.2}s elapsed, {cpu:.2}s CPU, {peak:.1} MiB peak, {} processes total.",
                    elapsed.as_secs_f64(),
                    stats.TotalProcesses
                );
            }
            Ok(reason.is_none())
        }

        fn supervise(&mut self) -> io::Result<i32> {
            if !self.sample("start", true)? {
                return Ok(STOPPED);
            }
            // Keep checking the deadline and system pressure even if Windows
            // is still creating the image. This thread can never resume it.
            let job = self.job.clone();
            let options = self.options.clone();
            let (tx, rx) = mpsc::channel();
            std::thread::Builder::new().spawn(move || {
                let _ = tx.send(Child::suspended(&job, &options));
            })?;
            let child = loop {
                match rx.recv_timeout(self.wait_interval()) {
                    Ok(result) => break result?,
                    Err(mpsc::RecvTimeoutError::Timeout) => {
                        if !self.sample("running", true)? {
                            return Ok(STOPPED);
                        }
                    }
                    Err(mpsc::RecvTimeoutError::Disconnected) => {
                        return Err(io::Error::other("process creation interrupted"));
                    }
                }
            };
            self.job.verify()?;
            if !self.sample("running", true)? {
                return Ok(STOPPED);
            }
            child.resume()?;
            loop {
                let code = child.wait(self.wait_interval())?;
                let state = match code {
                    None => "running",
                    Some(0) => "passed",
                    Some(_) => "failed",
                };
                if !self.sample(state, false)? {
                    return Ok(STOPPED);
                }
                if let Some(status) = code {
                    return Ok(status);
                }
            }
        }
    }

    pub fn run() -> i32 {
        let Some(options) = Options::parse(std::env::args_os().skip(1)) else {
            eprintln!("Usage: vayun-guard [--idle] [--compile] [--suite NAME] [--timeout SECONDS] -- ABSOLUTE.exe [ARGS...]");
            eprintln!("At most 900 seconds, or 3600 with --compile, which takes cargo.exe or a build-*.ps1 script.");
            return 2;
        };
        // Only this process and its child inherit the serial offline settings.
        std::env::set_var("CARGO_BUILD_JOBS", options.limits.jobs);
        std::env::set_var("RUST_TEST_THREADS", "1");
        std::env::set_var("VAYUN_LIVE", "0");
        std::env::set_var("OPENSKYDIVE_LIVE", "0");
        let memory = options.limits.memory / MIB;
        let cpu = options.limits.cpu / 100;
        let mut monitor = match Monitor::new(options) {
            Ok(monitor) => monitor,
            Err(error) => {
                eprintln!("Windows job unavailable: {error}.");
                return FAILED;
            }
        };
        eprintln!("Windows job: CPU <= {cpu}%, committed memory <= {memory} MiB, processes <= 32.");
        match monitor.supervise() {
            Ok(status) => status,
            Err(error) => {
                monitor.job.stop();
                let _ = monitor.sample("failed", false);
                eprintln!("Windows job failed: {error}.");
                FAILED
            }
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        fn options(args: &[&str]) -> Option<Options> {
            Options::parse(args.iter().map(OsString::from))
        }

        #[test]
        fn one_direct_executable_with_a_bounded_timeout_and_a_safe_label() {
            let tool = r"C:\Program Files\tool.exe";
            let standard = options(&["--", tool, "--", "one arg"]).unwrap();
            assert_eq!(standard.timeout, Duration::from_secs(900));
            assert_eq!(standard.limits, CHECK);
            assert_eq!(standard.suite, "check");
            assert!(!standard.idle);
            assert_eq!(standard.args, ["--", "one arg"]);
            let idle =
                options(&["--idle", "--suite", "test-1", "--timeout", "40", "--", tool]).unwrap();
            assert!(idle.idle);
            assert_eq!(idle.timeout, Duration::from_secs(40));
            assert_eq!(idle.suite, "test-1");
            for name in [
                "",
                "=formula",
                "a,b",
                "a\nb",
                "a b",
                "a/path",
                &"x".repeat(33),
            ] {
                assert!(options(&["--suite", name, "--", tool]).is_none());
            }
            for seconds in ["0", "-1", "901", "9999999999999999999999"] {
                assert!(options(&["--timeout", seconds, "--", tool]).is_none());
            }
            for bad in ["tool.exe", "x:tool.exe", r"C:\tool.cmd", r"C:\cmd.exe"] {
                assert!(options(&["--", bad]).is_none());
            }
            assert!(options(&["--idle", "--idle", "--", tool]).is_none());
            assert!(options(&["--timeout", "5", "--timeout", "5", "--", tool]).is_none());
        }

        #[test]
        fn only_a_compiler_run_gets_the_larger_limits() {
            let cargo = r"C:\Users\me\.cargo\bin\cargo.exe";
            let build = options(&["--compile", "--", cargo, "test", "--no-run"]).unwrap();
            assert_eq!(build.limits, COMPILE);
            assert_eq!(build.timeout, Duration::from_secs(3600));
            let timed =
                |seconds| options(&["--compile", "--timeout", seconds, "--", cargo, "build"]);
            assert!(timed("3600").is_some());
            assert!(timed("3601").is_none());
            assert!(options(&["--compile", "--compile", "--", cargo, "build"]).is_none());
            // Cargo also starts what it built. That is not a compiler run.
            let run = |args: &[&str]| options(&[&["--compile", "--", cargo][..], args].concat());
            for args in [
                &["build", "--release"][..],
                &["check"],
                &["clippy", "--tests", "--", "-D", "warnings"],
                &["test", "--lib", "--no-run"],
                &["bench", "--no-run"],
            ] {
                assert_eq!(run(args).unwrap().limits, COMPILE, "{args:?}");
            }
            for args in [
                &[][..],
                &["test"],
                &["test", "--lib", "--", "--no-run"],
                &["bench"],
                &["run"],
                &["run", "--no-run"],
                &["--locked", "test"],
                &["install", "tool"],
            ] {
                assert!(run(args).is_none(), "{args:?}");
            }
            // Cargo without the switch keeps the ordinary limits.
            assert_eq!(options(&["--", cargo, "test"]).unwrap().limits, CHECK);
            for program in [
                r"C:\python.exe",
                r"C:\node.exe",
                r"C:\vayun.exe",
                r"C:\not-cargo.exe",
            ] {
                assert!(options(&["--compile", "--", program]).is_none());
            }
            let script = |file: &str| {
                let shell = [r"C:\pwsh.exe", "-NoProfile", "-NonInteractive", "-File"];
                options(&[&["--compile", "--"][..], &shell[..], &[file][..]].concat())
            };
            assert_eq!(script(r"scripts\build-exe.ps1").unwrap().limits, COMPILE);
            for file in [
                r"scripts\tests\test_windows_artifact.ps1",
                r"build-old\measure.ps1",
                r"scripts\rebuild-exe.ps1",
                r"scripts\old\build-exe.ps1",
                r"C:\Temp\build-exe.ps1",
                r"scripts\..\build-exe.ps1",
                "build-exe.ps1",
            ] {
                assert!(script(file).is_none(), "{file}");
            }
            // It would start the finished installer. PowerShell takes a shorter name too.
            let with = |switch: &str| {
                let shell = [r"C:\pwsh.exe", "-NoProfile", "-NonInteractive", "-File"];
                let build = [r"scripts\build-exe.ps1", "-Name", "one", switch];
                options(&[&["--compile", "--"][..], &shell[..], &build[..]].concat())
            };
            assert!(with("-BuildInputs").is_some());
            for switch in [
                "-Install",
                "-install",
                "-I",
                "-Install:$true",
                "\u{2013}Install",
            ] {
                assert!(with(switch).is_none(), "{switch}");
            }
        }

        #[test]
        fn powershell_needs_noninteractive_script_file_mode() {
            for shell in [r"C:\pwsh.exe", r"C:\PowerShell.exe"] {
                let prefix = ["--", shell, "-NoProfile", "-NonInteractive"];
                assert!(
                    options(&[&prefix[..], &["-File", "scripts/check.ps1"]].concat()).is_some()
                );
                for flag in ["-Command", "-c", "-EncodedCommand"] {
                    assert!(
                        options(&[&prefix[..], &[flag, "scripts/check.ps1"]].concat()).is_none()
                    );
                }
                assert!(options(&[&prefix[..], &["-File", "-"]].concat()).is_none());
                assert!(options(&["--", shell, "-File", "scripts/check.ps1"]).is_none());
            }
        }

        #[test]
        fn command_arguments_survive_quotes_unicode_and_trailing_separators() {
            let program = OsStr::new(r"C:\Program Files\tool.exe");
            let args = ["", r"folder\", r#"a\"b"#, "ไทย & |"].map(OsString::from);
            let line = command_line(program, &args).unwrap();
            assert_eq!(line.last(), Some(&0));
            assert_eq!(
                String::from_utf16(&line[..line.len() - 1]).unwrap(),
                r#""C:\Program Files\tool.exe" "" "folder\\" "a\\\"b" "ไทย & |""#
            );
            assert!(command_line(program, &["a\0b".into()]).is_err());
            assert!(command_line(program, &["x".repeat(32767).into()]).is_err());
        }

        #[test]
        fn lower_bound_and_idle_memory_checks_use_system_headroom() {
            let gib = 1024 * MIB;
            let mut perf = PERFORMANCE_INFORMATION {
                PageSize: 4096,
                PhysicalTotal: 40 * gib / 4096,
                PhysicalAvailable: 13 * gib / 4096,
                CommitLimit: 40 * gib / 4096,
                CommitTotal: 28 * gib / 4096,
                ..Default::default()
            };
            assert!(pressure(&perf, true).is_none());
            perf.PhysicalAvailable = 12 * gib / 4096;
            assert!(pressure(&perf, true).unwrap().contains("70%"));
            perf.PhysicalTotal = 32 * gib / 4096;
            assert!(pressure(&perf, true).is_none());
            perf.CommitTotal += 1;
            assert!(pressure(&perf, true).unwrap().contains("commit"));
            perf.PhysicalAvailable -= 1;
            assert!(pressure(&perf, true).unwrap().contains("physical"));
            perf.PhysicalAvailable = 2 * gib / 4096;
            assert!(pressure(&perf, false).is_none());
            perf.PhysicalAvailable -= 1;
            assert!(pressure(&perf, false).unwrap().contains("physical"));
            perf.PhysicalAvailable += 1;
            perf.CommitTotal = 34 * gib / 4096;
            assert!(pressure(&perf, false).unwrap().contains("commit"));
            perf.CommitLimit = 8 * gib / 4096;
            perf.CommitTotal = 5 * gib / 4096;
            assert!(pressure(&perf, false).is_none());
            perf.CommitTotal += 1;
            assert!(pressure(&perf, false).unwrap().contains("commit"));
        }

        #[test]
        fn windows_limits_apply_to_an_empty_job_without_enrolling_the_test_process() {
            assert_eq!(CHECK.memory, 1920 * MIB);
            assert_eq!(COMPILE.memory, 6144 * MIB);
            let compiler = Job::new(COMPILE).unwrap();
            assert_eq!(compiler.limits().unwrap().JobMemoryLimit, 6144 * MIB);
            compiler.verify().unwrap();
            assert_eq!(compiler.cpu_rate().unwrap(), 10_000);
            let job = Job::new(CHECK).unwrap();
            assert_eq!(job.cpu_rate().unwrap(), 1000);
            // SAFETY: pseudo-handle is valid in this process.
            assert!(!job.contains(unsafe { GetCurrentProcess() }).unwrap());
            assert_eq!(job.accounting().unwrap().TotalProcesses, 0);
            let limits = job.limits().unwrap();
            assert_eq!(limits.JobMemoryLimit, 1920 * MIB);
            assert_eq!(limits.BasicLimitInformation.ActiveProcessLimit, 32);
            job.verify().unwrap();
        }
    }
}
