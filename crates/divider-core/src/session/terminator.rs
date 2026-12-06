//! Ending a session's process tree (spec 007 FR-005); one terminator per
//! OS. Unix: the program leads its own process group (the PTY's session),
//! so signals go to the group. Windows: the program and everything it
//! starts run in a job object that ends them all when it closes (ported
//! from the desktop's local terminals; herdr ends a pane's tree the same
//! way).

/// The session's PTY master; `None` once a Windows hangup closed it.
pub type Master = Option<super::pty::Pty>;

pub struct Terminator {
    #[cfg(unix)]
    pid: Option<i32>,
    #[cfg(windows)]
    job: Option<std::sync::Arc<job::Job>>,
}

impl Terminator {
    /// Takes charge of the program `pid` just started.
    pub fn new(pid: Option<u32>) -> Terminator {
        #[cfg(unix)]
        {
            Terminator {
                pid: pid.and_then(|p| i32::try_from(p).ok()),
            }
        }
        #[cfg(windows)]
        {
            let job = pid.and_then(|pid| {
                job::Job::new()
                    .and_then(|job| job.assign(pid).map(|()| job))
                    .inspect_err(|e| {
                        crate::log!("process {pid}: no job, its tree may outlive it: {e}")
                    })
                    .ok()
                    .map(std::sync::Arc::new)
            });
            Terminator { job }
        }
    }

    /// The program's job, shared with port attribution (spec 018).
    #[cfg(windows)]
    pub fn job(&self) -> Option<std::sync::Arc<job::Job>> {
        self.job.clone()
    }

    /// Asks the program to end: SIGHUP to its group, or on Windows closing
    /// the pseudo console (its console programs get `CTRL_CLOSE_EVENT`).
    pub fn hangup(&self, master: &mut Master) {
        #[cfg(unix)]
        {
            let _ = master;
            self.signal(libc::SIGHUP);
        }
        #[cfg(windows)]
        drop(master.take());
    }

    /// Ends the whole tree now.
    pub fn kill(&self) {
        #[cfg(unix)]
        self.signal(libc::SIGKILL);
        #[cfg(windows)]
        if let Some(job) = &self.job {
            job.terminate();
        }
    }

    #[cfg(unix)]
    fn signal(&self, sig: libc::c_int) {
        if let Some(pid) = self.pid {
            // SAFETY: plain signals to the program's group and itself.
            unsafe {
                libc::kill(-pid, sig);
                libc::kill(pid, sig);
            }
        }
    }
}

#[cfg(windows)]
pub(crate) mod job {
    use std::io;
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};

    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_BREAKAWAY_OK,
        JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
        JobObjectExtendedLimitInformation, SetInformationJobObject, TerminateJobObject,
    };
    use windows_sys::Win32::System::Threading::{
        OpenProcess, PROCESS_SET_QUOTA, PROCESS_TERMINATE,
    };

    /// A job that ends every process in it when it closes. Processes
    /// started with `CREATE_BREAKAWAY_FROM_JOB` may leave it (a daemon or
    /// WSL keeper started from a session must outlive it).
    pub struct Job(OwnedHandle);

    impl Job {
        pub fn new() -> io::Result<Job> {
            // SAFETY: null attributes and name create an anonymous job.
            let raw = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
            if raw.is_null() {
                return Err(io::Error::last_os_error());
            }
            // SAFETY: a fresh handle we own.
            let job = Job(unsafe { OwnedHandle::from_raw_handle(raw.cast()) });
            // SAFETY: plain data; zero is a valid start.
            let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { std::mem::zeroed() };
            limits.BasicLimitInformation.LimitFlags =
                JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE | JOB_OBJECT_LIMIT_BREAKAWAY_OK;
            // SAFETY: the buffer is the structure the class names, of its size.
            if unsafe {
                SetInformationJobObject(
                    job.raw(),
                    JobObjectExtendedLimitInformation,
                    (&raw const limits).cast(),
                    size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
                )
            } == 0
            {
                return Err(io::Error::last_os_error());
            }
            Ok(job)
        }

        pub(crate) fn raw(&self) -> windows_sys::Win32::Foundation::HANDLE {
            self.0.as_raw_handle().cast()
        }

        /// Puts process `pid` in the job; what it starts from then on is in
        /// the job too.
        pub fn assign(&self, pid: u32) -> io::Result<()> {
            // SAFETY: OpenProcess returns a new handle or null.
            let raw = unsafe { OpenProcess(PROCESS_SET_QUOTA | PROCESS_TERMINATE, 0, pid) };
            if raw.is_null() {
                return Err(io::Error::last_os_error());
            }
            // SAFETY: a fresh handle we own.
            let process = unsafe { OwnedHandle::from_raw_handle(raw.cast()) };
            // SAFETY: both handles are open.
            if unsafe { AssignProcessToJobObject(self.raw(), process.as_raw_handle().cast()) } == 0
            {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        }

        pub fn terminate(&self) {
            // SAFETY: the handle is open.
            unsafe { TerminateJobObject(self.raw(), 1) };
        }
    }
}
