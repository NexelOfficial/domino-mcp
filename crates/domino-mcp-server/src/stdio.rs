//! Keeps stdout exclusively for MCP protocol messages.
//!
//! Before the Notes runtime is loaded, the process's stdout is duplicated into a private
//! handle used only by the MCP transport, and the standard output handle (Win32 and CRT
//! level on Windows, file descriptor 1 on Unix) is redirected to stderr. Anything the native
//! runtime or a library prints to stdout then lands on stderr instead of corrupting JSON-RPC.

use std::fs::File;

#[cfg(windows)]
pub fn take_protocol_stdout() -> std::io::Result<File> {
    use std::os::windows::io::FromRawHandle;
    use windows_sys::Win32::Foundation::{DUPLICATE_SAME_ACCESS, DuplicateHandle, HANDLE, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Console::{GetStdHandle, STD_ERROR_HANDLE, STD_OUTPUT_HANDLE, SetStdHandle};
    use windows_sys::Win32::System::Threading::GetCurrentProcess;

    unsafe extern "C" {
        fn _dup2(fd1: i32, fd2: i32) -> i32;
    }

    // SAFETY: plain Win32/CRT handle manipulation on this process's standard handles.
    unsafe {
        let out = GetStdHandle(STD_OUTPUT_HANDLE);
        if out.is_null() || out == INVALID_HANDLE_VALUE {
            return Err(std::io::Error::other("no stdout handle"));
        }
        let mut dup: HANDLE = std::ptr::null_mut();
        let process = GetCurrentProcess();
        if DuplicateHandle(process, out, process, &mut dup, 0, 0, DUPLICATE_SAME_ACCESS) == 0 {
            return Err(std::io::Error::last_os_error());
        }
        let err = GetStdHandle(STD_ERROR_HANDLE);
        if !err.is_null() && err != INVALID_HANDLE_VALUE {
            SetStdHandle(STD_OUTPUT_HANDLE, err);
            _dup2(2, 1);
        }
        Ok(File::from_raw_handle(dup as _))
    }
}

#[cfg(unix)]
pub fn take_protocol_stdout() -> std::io::Result<File> {
    use std::os::fd::FromRawFd;
    // SAFETY: dup/dup2 on the process's own standard descriptors.
    unsafe {
        let fd = libc::dup(1);
        if fd < 0 {
            return Err(std::io::Error::last_os_error());
        }
        libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC);
        if libc::dup2(2, 1) < 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(File::from_raw_fd(fd))
    }
}
