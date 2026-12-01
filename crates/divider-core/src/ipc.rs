//! The daemon's local endpoint (specs/007 contracts/endpoint.md): a Unix
//! socket, or on Windows a named pipe that only this user (and SYSTEM) can
//! open, at this elevation level. The one place with endpoint code: the
//! daemon binds here; `divider proxy`, `divider hook` and the CLI inside a
//! session connect here (the client library gets a dialer around
//! [`connect`]).

use std::io;
use std::path::Path;
use std::time::Duration;

#[cfg(windows)]
pub use win::{elevated, no_inherit_std_handles, user_sid};

/// How long a client waits for a busy pipe (all instances in use).
#[cfg(windows)]
const BUSY_WAIT: Duration = Duration::from_secs(2);

/// The named pipe of `run_name` (the instance, with `-admin` for an
/// elevated daemon) for the user whose string SID is `sid`.
pub fn pipe_name(sid: &str, run_name: &str) -> String {
    format!(r"\\.\pipe\divider-{sid}-{run_name}")
}

/// Who may open the pipe: SYSTEM and the user `sid`, who owns it. An
/// elevated daemon's pipe also carries a High mandatory label (no write or
/// read up), which keeps the same user's unelevated processes out (FR-008).
pub fn pipe_sddl(sid: &str, elevated: bool) -> String {
    let mut sddl = format!("O:{sid}D:P(A;;GA;;;SY)(A;;GA;;;{sid})");
    if elevated {
        sddl.push_str("S:(ML;;NWNR;;;HI)");
    }
    sddl
}

#[cfg(unix)]
mod imp {
    use std::io;
    use std::os::unix::fs::PermissionsExt;
    use std::path::Path;
    use std::time::Duration;

    use tokio::io::{AsyncRead, AsyncWrite};
    use tokio::net::{UnixListener, UnixStream};

    use crate::paths::Paths;

    /// A client connection accepted by the daemon.
    pub type Stream = UnixStream;
    /// A blocking connection for sequential request/response use.
    pub type BlockingStream = std::os::unix::net::UnixStream;
    /// A client's connection to the daemon.
    pub type ClientStream = UnixStream;

    pub struct Listener(UnixListener);

    impl Listener {
        /// Replaces a stale socket and binds with mode 0600. Call inside the
        /// runtime.
        pub fn bind(paths: &Paths) -> io::Result<Listener> {
            match std::fs::remove_file(&paths.socket) {
                Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
                _ => {}
            }
            let listener = UnixListener::bind(&paths.socket)?;
            std::fs::set_permissions(&paths.socket, std::fs::Permissions::from_mode(0o600))?;
            Ok(Listener(listener))
        }

        /// A listening socket inherited through a handover (spec 009).
        /// Call inside the runtime.
        pub fn inherited(fd: std::os::fd::RawFd) -> io::Result<Listener> {
            use std::os::fd::FromRawFd;
            // SAFETY: the handover passed this listening socket to us alone.
            let std = unsafe { std::os::unix::net::UnixListener::from_raw_fd(fd) };
            std.set_nonblocking(true)?;
            Ok(Listener(UnixListener::from_std(std)?))
        }

        /// The listening socket's descriptor (handed on by a handover).
        pub fn raw_fd(&self) -> std::os::fd::RawFd {
            std::os::fd::AsRawFd::as_raw_fd(&self.0)
        }

        pub async fn accept(&mut self) -> io::Result<Stream> {
            Ok(self.0.accept().await?.0)
        }
    }

    pub fn split(
        stream: Stream,
    ) -> (
        impl AsyncRead + Send + Unpin + 'static,
        impl AsyncWrite + Send + Unpin + 'static,
    ) {
        stream.into_split()
    }

    pub async fn connect(endpoint: &Path) -> io::Result<UnixStream> {
        UnixStream::connect(endpoint).await
    }

    pub fn connect_blocking(
        endpoint: &Path,
        timeout: Option<Duration>,
    ) -> io::Result<BlockingStream> {
        let s = BlockingStream::connect(endpoint)?;
        s.set_read_timeout(timeout)?;
        s.set_write_timeout(timeout)?;
        Ok(s)
    }
}

#[cfg(windows)]
mod imp {
    use std::io;
    use std::os::windows::io::AsRawHandle;
    use std::path::{Path, PathBuf};
    use std::time::{Duration, Instant};

    use tokio::io::{AsyncRead, AsyncWrite};
    use tokio::net::windows::named_pipe::{
        ClientOptions, NamedPipeClient, NamedPipeServer, ServerOptions,
    };
    use windows_sys::Win32::Foundation::{ERROR_ACCESS_DENIED, ERROR_PIPE_BUSY};

    use super::{BUSY_WAIT, pipe_sddl, win};
    use crate::log;
    use crate::paths::Paths;

    /// A client connection accepted by the daemon.
    pub type Stream = NamedPipeServer;
    /// A blocking connection for sequential request/response use only:
    /// synchronous pipe handles serialise reads with writes.
    pub type BlockingStream = std::fs::File;
    /// A client's connection to the daemon.
    pub type ClientStream = NamedPipeClient;

    pub struct Listener {
        name: PathBuf,
        security: win::SecurityDescriptor,
        /// The instance the next client connects to.
        next: NamedPipeServer,
    }

    impl Listener {
        /// Creates the first pipe instance; fails if the name exists.
        pub fn bind(paths: &Paths) -> io::Result<Listener> {
            let security =
                win::SecurityDescriptor::from_sddl(&pipe_sddl(&win::user_sid()?, paths.elevated))?;
            let next = create(&paths.socket, &security, true).map_err(|e| {
                if e.raw_os_error() == Some(ERROR_ACCESS_DENIED as i32) {
                    io::Error::other(format!(
                        "the endpoint {} already exists (another daemon or another program holds it)",
                        paths.socket.display()
                    ))
                } else {
                    e
                }
            })?;
            Ok(Listener {
                name: paths.socket.clone(),
                security,
                next,
            })
        }

        /// Waits for a client; a new instance is ready before it returns.
        pub async fn accept(&mut self) -> io::Result<Stream> {
            loop {
                match self.next.connect().await {
                    Ok(()) => {
                        let fresh = create(&self.name, &self.security, false)?;
                        return Ok(std::mem::replace(&mut self.next, fresh));
                    }
                    // A client that left before the connect completed.
                    Err(e) => {
                        log!("pipe connect: {e}");
                        self.next = create(&self.name, &self.security, false)?;
                    }
                }
            }
        }
    }

    fn create(
        name: &Path,
        security: &win::SecurityDescriptor,
        first: bool,
    ) -> io::Result<NamedPipeServer> {
        let mut attributes = security.attributes();
        // SAFETY: the attributes point at a security descriptor that lives
        // as long as the listener; the call copies what it needs.
        unsafe {
            ServerOptions::new()
                .first_pipe_instance(first)
                .reject_remote_clients(true)
                .create_with_security_attributes_raw(name, (&raw mut attributes).cast())
        }
    }

    pub fn split(
        stream: Stream,
    ) -> (
        impl AsyncRead + Send + Unpin + 'static,
        impl AsyncWrite + Send + Unpin + 'static,
    ) {
        tokio::io::split(stream)
    }

    fn busy(e: &io::Error) -> bool {
        e.raw_os_error() == Some(ERROR_PIPE_BUSY as i32)
    }

    pub async fn connect(endpoint: &Path) -> io::Result<NamedPipeClient> {
        let deadline = Instant::now() + BUSY_WAIT;
        let client = loop {
            match ClientOptions::new().open(endpoint) {
                Ok(c) => break c,
                Err(e) if busy(&e) && Instant::now() < deadline => {
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
                Err(e) => return Err(e),
            }
        };
        win::check_server(client.as_raw_handle().cast(), endpoint)?;
        Ok(client)
    }

    /// `timeout` is not available on pipe handles; callers are bounded by
    /// their own caller (Claude Code's hook timeout).
    pub fn connect_blocking(
        endpoint: &Path,
        _timeout: Option<Duration>,
    ) -> io::Result<BlockingStream> {
        let deadline = Instant::now() + BUSY_WAIT;
        let file = loop {
            match std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .open(endpoint)
            {
                Ok(f) => break f,
                Err(e) if busy(&e) && Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(50));
                }
                Err(e) => return Err(e),
            }
        };
        win::check_server(file.as_raw_handle().cast(), endpoint)?;
        Ok(file)
    }
}

pub use imp::{BlockingStream, ClientStream, Listener, Stream, split};

/// Connects to the daemon at `endpoint` (Windows: checks that the pipe's
/// server runs as this user at this elevation level). `NotFound` or a
/// refused connection: no daemon.
pub async fn connect(endpoint: &Path) -> io::Result<ClientStream> {
    imp::connect(endpoint).await
}

/// A blocking connection for one request/response exchange at a time;
/// `timeout` bounds each read and write on Unix.
pub fn connect_blocking(endpoint: &Path, timeout: Option<Duration>) -> io::Result<BlockingStream> {
    imp::connect_blocking(endpoint, timeout)
}

/// A blocking request/response on a daemon endpoint (hooks, the proxy's
/// handover): sends request `id` and returns its answer, skipping other
/// frames.
pub fn call(
    s: &mut (impl io::Read + io::Write),
    id: u64,
    name: &str,
    params: impl serde::Serialize,
) -> Result<serde_json::Value, String> {
    use divider_proto::Frame;
    use divider_proto::rpc::{self, Message};
    let frame =
        rpc::control_frame(&Message::request(id, name, params)).map_err(|e| e.to_string())?;
    s.write_all(&frame).map_err(|e| format!("{name}: {e}"))?;
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        while let Some((frame, used)) = Frame::decode(&buf).map_err(|e| e.to_string())? {
            buf.drain(..used);
            if let Frame::Control(json) = frame
                && let Ok(Message::Response { id: got, result }) = Message::decode(&json)
                && got == id
            {
                return result.map_err(|e| format!("{name}: {e}"));
            }
        }
        let n = s.read(&mut chunk).map_err(|e| format!("{name}: {e}"))?;
        if n == 0 {
            return Err(format!("{name}: connection closed"));
        }
        buf.extend_from_slice(&chunk[..n]);
    }
}

/// Windows tokens, security descriptors and handle inheritance.
#[cfg(windows)]
mod win {
    use std::io;
    use std::os::windows::io::{FromRawHandle, OwnedHandle};
    use std::path::Path;
    use std::sync::LazyLock;

    use windows_sys::Win32::Foundation::{
        HANDLE, HANDLE_FLAG_INHERIT, INVALID_HANDLE_VALUE, LocalFree, SetHandleInformation,
    };
    use windows_sys::Win32::Security::Authorization::{
        ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
        SDDL_REVISION_1,
    };
    use windows_sys::Win32::Security::{
        GetTokenInformation, PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES, TOKEN_ELEVATION,
        TOKEN_QUERY, TOKEN_USER, TokenElevation, TokenUser,
    };
    use windows_sys::Win32::System::Console::{
        GetStdHandle, STD_ERROR_HANDLE, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE,
    };
    use windows_sys::Win32::System::Pipes::GetNamedPipeServerProcessId;
    use windows_sys::Win32::System::Threading::{
        GetCurrentProcess, OpenProcess, OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION,
    };

    /// A security descriptor from SDDL, freed on drop.
    pub struct SecurityDescriptor(PSECURITY_DESCRIPTOR);

    // SAFETY: the descriptor is immutable after creation and only read.
    unsafe impl Send for SecurityDescriptor {}
    // SAFETY: as above.
    unsafe impl Sync for SecurityDescriptor {}

    impl SecurityDescriptor {
        pub fn from_sddl(sddl: &str) -> io::Result<SecurityDescriptor> {
            let wide: Vec<u16> = sddl.encode_utf16().chain([0]).collect();
            let mut sd: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
            // SAFETY: a NUL-terminated string and an out pointer.
            let ok = unsafe {
                ConvertStringSecurityDescriptorToSecurityDescriptorW(
                    wide.as_ptr(),
                    SDDL_REVISION_1,
                    &raw mut sd,
                    std::ptr::null_mut(),
                )
            };
            if ok == 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(SecurityDescriptor(sd))
        }

        pub fn attributes(&self) -> SECURITY_ATTRIBUTES {
            SECURITY_ATTRIBUTES {
                nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
                lpSecurityDescriptor: self.0,
                bInheritHandle: 0,
            }
        }
    }

    impl Drop for SecurityDescriptor {
        fn drop(&mut self) {
            // SAFETY: allocated by the conversion above with LocalAlloc.
            unsafe { LocalFree(self.0) };
        }
    }

    /// (string SID of the user, elevated) of a process handle.
    fn identity(process: HANDLE) -> io::Result<(String, bool)> {
        let mut raw: HANDLE = std::ptr::null_mut();
        // SAFETY: `process` is a valid process handle; out pointer.
        if unsafe { OpenProcessToken(process, TOKEN_QUERY, &raw mut raw) } == 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: a fresh handle we own.
        let token = unsafe { OwnedHandle::from_raw_handle(raw.cast()) };
        let token_handle: HANDLE = std::os::windows::io::AsRawHandle::as_raw_handle(&token).cast();
        let mut len = 0u32;
        // SAFETY: a size query; it fails with the needed length.
        unsafe {
            GetTokenInformation(
                token_handle,
                TokenUser,
                std::ptr::null_mut(),
                0,
                &raw mut len,
            )
        };
        // u64 elements keep the buffer aligned for TOKEN_USER.
        let mut buf = vec![0u64; (len as usize).div_ceil(8).max(1)];
        // SAFETY: the buffer holds `len` bytes.
        if unsafe {
            GetTokenInformation(
                token_handle,
                TokenUser,
                buf.as_mut_ptr().cast(),
                len,
                &raw mut len,
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: the call filled a TOKEN_USER at the start of the buffer.
        let user = unsafe { &*buf.as_ptr().cast::<TOKEN_USER>() };
        let mut text = std::ptr::null_mut();
        // SAFETY: a SID from the token; out pointer freed below.
        if unsafe { ConvertSidToStringSidW(user.User.Sid, &raw mut text) } == 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: a NUL-terminated string from the conversion.
        let sid = unsafe {
            let mut n = 0;
            while *text.add(n) != 0 {
                n += 1;
            }
            let s = String::from_utf16_lossy(std::slice::from_raw_parts(text, n));
            LocalFree(text.cast());
            s
        };
        let mut elevation = TOKEN_ELEVATION { TokenIsElevated: 0 };
        // SAFETY: the buffer is a TOKEN_ELEVATION of its size.
        if unsafe {
            GetTokenInformation(
                token_handle,
                TokenElevation,
                (&raw mut elevation).cast(),
                size_of::<TOKEN_ELEVATION>() as u32,
                &raw mut len,
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok((sid, elevation.TokenIsElevated != 0))
    }

    fn me() -> io::Result<&'static (String, bool)> {
        // SAFETY: the pseudo handle of this process needs no closing.
        static ME: LazyLock<Result<(String, bool), String>> =
            LazyLock::new(|| identity(unsafe { GetCurrentProcess() }).map_err(|e| e.to_string()));
        ME.as_ref()
            .map_err(|e| io::Error::other(format!("this process's user: {e}")))
    }

    /// This process's user as a string SID (`S-1-5-21-…`).
    pub fn user_sid() -> io::Result<String> {
        me().map(|(sid, _)| sid.clone())
    }

    /// This process runs elevated (administrator).
    pub fn elevated() -> bool {
        me().is_ok_and(|(_, elevated)| *elevated)
    }

    /// Fails unless the pipe's server process runs as this user at this
    /// elevation level (defeats a squatter that created the name first).
    pub fn check_server(pipe: HANDLE, name: &Path) -> io::Result<()> {
        let mut pid = 0u32;
        // SAFETY: a pipe client handle; out pointer.
        if unsafe { GetNamedPipeServerProcessId(pipe, &raw mut pid) } == 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: OpenProcess returns a new handle or null.
        let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
        let same = !process.is_null() && {
            // SAFETY: a fresh handle we own.
            let process = unsafe { OwnedHandle::from_raw_handle(process.cast()) };
            let raw = std::os::windows::io::AsRawHandle::as_raw_handle(&process).cast();
            let theirs = identity(raw);
            matches!((theirs, me()), (Ok(t), Ok(m)) if t == *m)
        };
        if same {
            Ok(())
        } else {
            Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                format!(
                    "the pipe {} is served by another user or elevation level",
                    name.display()
                ),
            ))
        }
    }

    /// Keeps this process's standard handles out of every child it starts
    /// from now on, so a detached daemon never holds the starting client's
    /// or sshd's pipes open (Win32-OpenSSH#2452).
    pub fn no_inherit_std_handles() {
        for id in [STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, STD_ERROR_HANDLE] {
            // SAFETY: plain handle queries and flag changes on our own handles.
            unsafe {
                let h = GetStdHandle(id);
                if !h.is_null() && h != INVALID_HANDLE_VALUE {
                    SetHandleInformation(h, HANDLE_FLAG_INHERIT, 0);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SID: &str = "S-1-5-21-1004336348-1177238915-682003330-1001";

    #[test]
    fn pipe_names_carry_user_instance_and_elevation() {
        assert_eq!(
            pipe_name(SID, "0.0.1-0123456789abcdef"),
            format!(r"\\.\pipe\divider-{SID}-0.0.1-0123456789abcdef")
        );
        assert_ne!(
            pipe_name(SID, "0.0.1-0123456789abcdef"),
            pipe_name(SID, "0.0.1-0123456789abcdef-admin")
        );
    }

    #[test]
    fn sddl_admits_only_the_user_and_system() {
        assert_eq!(
            pipe_sddl(SID, false),
            format!("O:{SID}D:P(A;;GA;;;SY)(A;;GA;;;{SID})")
        );
        let elevated = pipe_sddl(SID, true);
        assert!(elevated.starts_with(&pipe_sddl(SID, false)));
        // High integrity, no write-up and no read-up: unelevated processes
        // of the same user cannot open it.
        assert!(elevated.ends_with("S:(ML;;NWNR;;;HI)"), "{elevated}");
        // Protected DACL: nothing inherited, no Everyone/Users entries.
        for s in [pipe_sddl(SID, false), elevated] {
            assert!(s.contains("D:P("));
            assert!(!s.contains(";WD)") && !s.contains(";BU)") && !s.contains(";AU)"));
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn unix_endpoint_round_trip() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let dir = crate::daemon::tests::test_dir("ipc");
        let paths = crate::paths::Paths::new(&dir, "0.0.1-test");
        paths.create().unwrap();
        let mut listener = Listener::bind(&paths).unwrap();
        let mode = std::fs::metadata(&paths.socket).unwrap();
        assert_eq!(
            std::os::unix::fs::PermissionsExt::mode(&mode.permissions()) & 0o777,
            0o600
        );
        let server = tokio::spawn(async move {
            let (mut rd, mut wr) = split(listener.accept().await.unwrap());
            let mut buf = [0u8; 4];
            rd.read_exact(&mut buf).await.unwrap();
            wr.write_all(&buf).await.unwrap();
        });
        let mut c = connect(&paths.socket).await.unwrap();
        c.write_all(b"ping").await.unwrap();
        let mut back = [0u8; 4];
        c.read_exact(&mut back).await.unwrap();
        assert_eq!(&back, b"ping");
        server.await.unwrap();
        // A second bind replaces the stale socket.
        drop(Listener::bind(&paths).unwrap());
    }
}
