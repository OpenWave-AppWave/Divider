//! Platform specifics in one place (constitution VII): glass availability, process metrics,
//! machine information. Windows implementations; other platforms report "unknown".

use std::time::Duration;

/// Whether the window may use the blurred backdrop: Windows "Transparency effects" on and
/// not a Remote Desktop session (research.md R10).
#[must_use]
pub fn glass_available() -> bool {
    imp::glass_available()
}

/// Whether the user turned animation effects off (Windows: Settings → Accessibility → Animation
/// effects); the tracking arc then stands still (spec 008 R16).
#[must_use]
pub fn reduced_motion() -> bool {
    imp::reduced_motion()
}

/// CPU time (kernel + user) used by this process so far.
#[must_use]
pub fn process_cpu_time() -> Option<Duration> {
    imp::process_cpu_time()
}

/// Private bytes of this process.
#[must_use]
pub fn private_bytes() -> Option<u64> {
    imp::private_bytes()
}

/// "Windows 11 Pro 26100"-style OS description.
#[must_use]
pub fn os_description() -> Option<String> {
    imp::os_description()
}

/// CPU model name.
#[must_use]
pub fn cpu_name() -> Option<String> {
    imp::cpu_name()
}

#[cfg(windows)]
mod imp {
    use std::time::Duration;

    use windows_sys::Win32::Foundation::{ERROR_SUCCESS, FILETIME};
    use windows_sys::Win32::System::ProcessStatus::{
        GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX,
    };
    use windows_sys::Win32::System::Registry::{
        HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RRF_RT_REG_DWORD, RRF_RT_REG_SZ, RegGetValueW,
    };
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetSystemMetrics, SM_REMOTESESSION, SPI_GETCLIENTAREAANIMATION, SystemParametersInfoW,
    };

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(Some(0)).collect()
    }

    fn reg_dword(root: HKEY, key: &str, value: &str) -> Option<u32> {
        let (key, value) = (wide(key), wide(value));
        let mut data = 0u32;
        let mut size = std::mem::size_of::<u32>() as u32;
        // SAFETY: valid NUL-terminated strings and a DWORD-sized buffer.
        let status = unsafe {
            RegGetValueW(
                root,
                key.as_ptr(),
                value.as_ptr(),
                RRF_RT_REG_DWORD,
                std::ptr::null_mut(),
                (&raw mut data).cast(),
                &raw mut size,
            )
        };
        (status == ERROR_SUCCESS).then_some(data)
    }

    fn reg_string(root: HKEY, key: &str, value: &str) -> Option<String> {
        let (key, value) = (wide(key), wide(value));
        let mut buffer = vec![0u16; 512];
        let mut size = (buffer.len() * 2) as u32;
        // SAFETY: valid NUL-terminated strings; `size` is the buffer size in bytes.
        let status = unsafe {
            RegGetValueW(
                root,
                key.as_ptr(),
                value.as_ptr(),
                RRF_RT_REG_SZ,
                std::ptr::null_mut(),
                buffer.as_mut_ptr().cast(),
                &raw mut size,
            )
        };
        if status != ERROR_SUCCESS {
            return None;
        }
        let len = buffer.iter().position(|c| *c == 0).unwrap_or(buffer.len());
        Some(String::from_utf16_lossy(&buffer[..len]).trim().to_owned())
    }

    pub fn glass_available() -> bool {
        // SAFETY: no preconditions.
        let remote = unsafe { GetSystemMetrics(SM_REMOTESESSION) } != 0;
        let transparency = reg_dword(
            HKEY_CURRENT_USER,
            r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize",
            "EnableTransparency",
        )
        // Missing value: Windows' default is on.
        .is_none_or(|v| v != 0);
        transparency && !remote
    }

    pub fn reduced_motion() -> bool {
        let mut enabled: i32 = 1;
        // SAFETY: SPI_GETCLIENTAREAANIMATION writes one BOOL into the given buffer.
        let ok = unsafe {
            SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, (&raw mut enabled).cast(), 0)
        };
        ok != 0 && enabled == 0
    }

    fn duration(time: FILETIME) -> Duration {
        let ticks = (u64::from(time.dwHighDateTime) << 32) | u64::from(time.dwLowDateTime);
        Duration::from_nanos(ticks.saturating_mul(100))
    }

    pub fn process_cpu_time() -> Option<Duration> {
        let zero = FILETIME {
            dwLowDateTime: 0,
            dwHighDateTime: 0,
        };
        let (mut created, mut exited, mut kernel, mut user) = (zero, zero, zero, zero);
        // SAFETY: the pseudo handle of this process and valid out pointers.
        let ok = unsafe {
            GetProcessTimes(
                GetCurrentProcess(),
                &raw mut created,
                &raw mut exited,
                &raw mut kernel,
                &raw mut user,
            )
        };
        (ok != 0).then(|| duration(kernel) + duration(user))
    }

    pub fn private_bytes() -> Option<u64> {
        // SAFETY: zeroed is a valid value for this plain C struct.
        let mut counters: PROCESS_MEMORY_COUNTERS_EX = unsafe { std::mem::zeroed() };
        counters.cb = std::mem::size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32;
        // SAFETY: the EX struct starts with PROCESS_MEMORY_COUNTERS and `cb` says its size.
        let ok = unsafe {
            GetProcessMemoryInfo(
                GetCurrentProcess(),
                (&raw mut counters).cast::<PROCESS_MEMORY_COUNTERS>(),
                counters.cb,
            )
        };
        (ok != 0).then_some(counters.PrivateUsage as u64)
    }

    pub fn os_description() -> Option<String> {
        let key = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion";
        let build = reg_string(HKEY_LOCAL_MACHINE, key, "CurrentBuild")?;
        // ProductName still says "Windows 10" on Windows 11; the build number decides.
        let name = if build.parse::<u32>().is_ok_and(|b| b >= 22_000) {
            "Windows 11"
        } else {
            "Windows 10"
        };
        let edition = reg_string(HKEY_LOCAL_MACHINE, key, "EditionID").unwrap_or_default();
        let display = reg_string(HKEY_LOCAL_MACHINE, key, "DisplayVersion").unwrap_or_default();
        Some(format!("{name} {edition} {display} build {build}").replace("  ", " "))
    }

    pub fn cpu_name() -> Option<String> {
        reg_string(
            HKEY_LOCAL_MACHINE,
            r"HARDWARE\DESCRIPTION\System\CentralProcessor\0",
            "ProcessorNameString",
        )
    }
}

#[cfg(not(windows))]
mod imp {
    use std::time::Duration;

    pub fn glass_available() -> bool {
        false
    }
    pub fn reduced_motion() -> bool {
        false
    }
    pub fn process_cpu_time() -> Option<Duration> {
        None
    }
    pub fn private_bytes() -> Option<u64> {
        None
    }
    pub fn os_description() -> Option<String> {
        None
    }
    pub fn cpu_name() -> Option<String> {
        None
    }
}
