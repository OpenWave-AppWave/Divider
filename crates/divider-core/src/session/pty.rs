//! The session's pseudo-terminal master, and on Unix the pieces a handover
//! needs (spec 009 research R4): a master adopted from an inherited fd, a
//! reader that stops without losing a byte it read, and waiting for the
//! program's exit without reaping it.

use std::io;

use portable_pty::{MasterPty, PtySize};

/// A session's PTY master: the one portable-pty opened, or (Unix) one
/// inherited from the previous build's daemon.
pub enum Pty {
    Native(Box<dyn MasterPty + Send>),
    #[cfg(unix)]
    Adopted(std::os::fd::OwnedFd),
}

impl Pty {
    pub fn resize(&self, cols: u16, rows: u16) -> io::Result<()> {
        let size = PtySize {
            rows,
            cols,
            pixel_width: 0,
            pixel_height: 0,
        };
        match self {
            Pty::Native(m) => m.resize(size).map_err(io::Error::other),
            #[cfg(unix)]
            Pty::Adopted(fd) => {
                use std::os::fd::AsRawFd;
                let ws = libc::winsize {
                    ws_row: rows,
                    ws_col: cols,
                    ws_xpixel: 0,
                    ws_ypixel: 0,
                };
                // SAFETY: TIOCSWINSZ reads a winsize from the pointer.
                if unsafe { libc::ioctl(fd.as_raw_fd(), libc::TIOCSWINSZ as _, &raw const ws) } != 0
                {
                    return Err(io::Error::last_os_error());
                }
                Ok(())
            }
        }
    }

    /// The master's file descriptor.
    #[cfg(unix)]
    pub fn raw_fd(&self) -> std::os::fd::RawFd {
        use std::os::fd::AsRawFd;
        match self {
            Pty::Native(m) => m.as_raw_fd().unwrap_or(-1),
            Pty::Adopted(fd) => fd.as_raw_fd(),
        }
    }

    /// The terminal's foreground process group.
    #[cfg(unix)]
    pub fn foreground(&self) -> Option<i32> {
        // SAFETY: tcgetpgrp only reads the terminal's state.
        match unsafe { libc::tcgetpgrp(self.raw_fd()) } {
            pid if pid > 0 => Some(pid),
            _ => None,
        }
    }
}

#[cfg(unix)]
pub use unix::*;

#[cfg(unix)]
mod unix {
    use std::fs::File;
    use std::io::{self, Read};
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};

    /// Wakes a reader blocked waiting for output (a self-pipe's write end).
    pub struct Waker(OwnedFd);

    /// The reader's end of the self-pipe.
    pub struct WakeReader(OwnedFd);

    /// A new self-pipe.
    pub fn waker() -> io::Result<(Waker, WakeReader)> {
        let mut fds = [0; 2];
        // SAFETY: pipe fills two descriptors on success.
        if unsafe { libc::pipe(fds.as_mut_ptr()) } != 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: both are fresh descriptors we own.
        let (read, write) = unsafe { (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1])) };
        for fd in [&read, &write] {
            set_cloexec(fd.as_raw_fd(), true)?;
        }
        Ok((Waker(write), WakeReader(read)))
    }

    impl Waker {
        pub fn wake(&self) {
            // SAFETY: writes one byte from a valid buffer.
            unsafe { libc::write(self.0.as_raw_fd(), [1u8].as_ptr().cast(), 1) };
        }
    }

    impl WakeReader {
        /// Consumes pending wake-ups.
        fn clear(&self) {
            let mut b = [0u8; 16];
            // SAFETY: reads into a valid buffer; only called when readable.
            unsafe { libc::read(self.0.as_raw_fd(), b.as_mut_ptr().cast(), b.len()) };
        }
    }

    /// What a reader's wait ended with.
    pub enum Ready {
        /// The master has output (or hung up: the read tells).
        Output,
        /// The waker fired.
        Woken,
    }

    /// Waits until `fd` is readable or `waker` fires. `poll` on Linux;
    /// `select` on macOS, whose `poll` does not work on terminals.
    pub fn wait_readable(fd: RawFd, waker: &WakeReader) -> io::Result<Ready> {
        let wake = waker.0.as_raw_fd();
        loop {
            #[cfg(not(target_os = "macos"))]
            let (output, woken) = {
                let mut fds = [
                    libc::pollfd {
                        fd,
                        events: libc::POLLIN,
                        revents: 0,
                    },
                    libc::pollfd {
                        fd: wake,
                        events: libc::POLLIN,
                        revents: 0,
                    },
                ];
                // SAFETY: two valid pollfd entries.
                if unsafe { libc::poll(fds.as_mut_ptr(), 2, -1) } < 0 {
                    let e = io::Error::last_os_error();
                    if e.kind() == io::ErrorKind::Interrupted {
                        continue;
                    }
                    return Err(e);
                }
                (fds[0].revents != 0, fds[1].revents != 0)
            };
            #[cfg(target_os = "macos")]
            let (output, woken) = {
                // SAFETY: fd_set is plain data; FD_* only touch it.
                unsafe {
                    let mut set: libc::fd_set = std::mem::zeroed();
                    libc::FD_ZERO(&mut set);
                    libc::FD_SET(fd, &mut set);
                    libc::FD_SET(wake, &mut set);
                    let n = libc::select(
                        fd.max(wake) + 1,
                        &mut set,
                        std::ptr::null_mut(),
                        std::ptr::null_mut(),
                        std::ptr::null_mut(),
                    );
                    if n < 0 {
                        let e = io::Error::last_os_error();
                        if e.kind() == io::ErrorKind::Interrupted {
                            continue;
                        }
                        return Err(e);
                    }
                    (libc::FD_ISSET(fd, &set), libc::FD_ISSET(wake, &set))
                }
            };
            if woken {
                waker.clear();
                return Ok(Ready::Woken);
            }
            if output {
                return Ok(Ready::Output);
            }
        }
    }

    /// Reads after [`wait_readable`] said `Output`; `None` at EOF (the
    /// slave side closed: EIO on Linux) or on an error.
    pub fn read_chunk(reader: &mut dyn Read, buf: &mut [u8]) -> Option<usize> {
        loop {
            match reader.read(buf) {
                Ok(0) => return None,
                Ok(n) => return Some(n),
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(_) => return None,
            }
        }
    }

    /// Blocks until child `pid` has exited, without reaping it, so a
    /// handover can leave the zombie (and its status) to the next build.
    /// `false` if `pid` is not our child.
    pub fn wait_exit(pid: i32) -> bool {
        loop {
            // SAFETY: siginfo_t is plain data filled by waitid.
            let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
            let r = unsafe {
                libc::waitid(
                    libc::P_PID,
                    pid as libc::id_t,
                    &raw mut info,
                    libc::WEXITED | libc::WNOWAIT,
                )
            };
            if r == 0 {
                return true;
            }
            if io::Error::last_os_error().kind() != io::ErrorKind::Interrupted {
                return false;
            }
        }
    }

    /// Reaps child `pid` if it exited: `Some(code)` (a signal counts as 1,
    /// like portable-pty), `Some(None)` if it is not our child (any more),
    /// `None` while it runs.
    pub fn reap(pid: i32) -> Option<Option<u32>> {
        let mut status = 0;
        // SAFETY: waitpid writes the status word.
        match unsafe { libc::waitpid(pid, &raw mut status, libc::WNOHANG) } {
            0 => None,
            r if r == pid => Some(Some(if libc::WIFEXITED(status) {
                libc::WEXITSTATUS(status) as u32
            } else {
                1
            })),
            _ => Some(None),
        }
    }

    /// Sets or clears `FD_CLOEXEC`.
    pub fn set_cloexec(fd: RawFd, on: bool) -> io::Result<()> {
        // SAFETY: F_GETFD/F_SETFD only change descriptor flags.
        unsafe {
            let flags = libc::fcntl(fd, libc::F_GETFD);
            if flags < 0 {
                return Err(io::Error::last_os_error());
            }
            let flags = if on {
                flags | libc::FD_CLOEXEC
            } else {
                flags & !libc::FD_CLOEXEC
            };
            if libc::fcntl(fd, libc::F_SETFD, flags) < 0 {
                return Err(io::Error::last_os_error());
            }
        }
        Ok(())
    }

    /// A new descriptor for the same open file, close-on-exec.
    pub fn dup(fd: RawFd) -> io::Result<File> {
        // SAFETY: F_DUPFD_CLOEXEC returns a new descriptor or -1.
        let new = unsafe { libc::fcntl(fd, libc::F_DUPFD_CLOEXEC, 3) };
        if new < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: a fresh descriptor we own.
        Ok(unsafe { File::from_raw_fd(new) })
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn exit_is_seen_without_reaping_then_reaped_with_its_code() {
        let child = std::process::Command::new("sh")
            .args(["-c", "exit 7"])
            .spawn()
            .unwrap();
        let pid = child.id() as i32;
        assert!(wait_exit(pid));
        // Still a zombie: waiting again returns at once, and it reaps once.
        assert!(wait_exit(pid));
        assert_eq!(reap(pid), Some(Some(7)));
        assert_eq!(reap(pid), Some(None), "gone after reaping");
        assert!(!wait_exit(pid));
        drop(child);
    }

    #[test]
    #[allow(clippy::zombie_processes)] // reaped by `reap`, the code under test
    fn a_running_child_is_not_reaped() {
        let mut child = std::process::Command::new("sleep")
            .arg("5")
            .spawn()
            .unwrap();
        assert_eq!(reap(child.id() as i32), None);
        child.kill().unwrap();
        assert!(wait_exit(child.id() as i32));
        assert_eq!(
            reap(child.id() as i32),
            Some(Some(1)),
            "a signal counts as 1"
        );
    }

    #[test]
    fn waker_interrupts_a_wait_and_output_wins_otherwise() {
        let (waker, wake) = waker().unwrap();
        let (r, mut w) = std::os::unix::net::UnixStream::pair().unwrap();
        waker.wake();
        assert!(matches!(
            wait_readable(std::os::fd::AsRawFd::as_raw_fd(&r), &wake).unwrap(),
            Ready::Woken
        ));
        std::io::Write::write_all(&mut w, b"x").unwrap();
        assert!(matches!(
            wait_readable(std::os::fd::AsRawFd::as_raw_fd(&r), &wake).unwrap(),
            Ready::Output
        ));
    }
}
