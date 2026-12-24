//! Prepares `dbghelp.dll`, which names the functions of a stack trace on
//! Windows (MSVC builds).
//!
//! The standard library does this too, on the first trace that needs it, but
//! only once and without looking at the result. Listing the process's modules,
//! which is part of it, fails when another thread loads or unloads a DLL at
//! that moment, and every trace of the process then consists of `<unknown>`
//! frames. Here that step is retried, before the standard library's attempt,
//! which finds the work done.

use std::ptr;
use std::sync::Mutex;

use windows_sys::Win32::Foundation::{CloseHandle, FALSE, HANDLE};
use windows_sys::Win32::System::Diagnostics::Debug::{
    SYMOPT_DEFERRED_LOADS, SymGetOptions, SymGetSearchPathW, SymInitializeW, SymRefreshModuleList, SymSetOptions,
    SymSetSearchPathW,
};
use windows_sys::Win32::System::Threading::{
    CreateMutexW, GetCurrentProcess, GetCurrentProcessId, INFINITE, ReleaseMutex, WaitForSingleObject,
};

/// How often to list the modules before leaving it to the next stack trace.
const ATTEMPTS: u32 = 50;

/// The mutex under which the standard library (and the `backtrace` crate) use
/// `dbghelp.dll`, which is not thread-safe.
struct DbgHelpLock(HANDLE);

impl DbgHelpLock {
    fn acquire() -> Option<Self> {
        // SAFETY: name is NUL-terminated; the handle is checked before use.
        unsafe {
            let name = super::windows::wide(&format!("Local\\RustBacktraceMutex{:08X}", GetCurrentProcessId()));
            let handle = CreateMutexW(ptr::null(), FALSE, name.as_ptr());
            if handle.is_null() {
                return None;
            }
            WaitForSingleObject(handle, INFINITE);
            Some(Self(handle))
        }
    }
}

impl Drop for DbgHelpLock {
    fn drop(&mut self) {
        // SAFETY: this thread owns the mutex, and the handle is closed once.
        unsafe {
            ReleaseMutex(self.0);
            CloseHandle(self.0);
        }
    }
}

/// Makes the functions of the process's modules known to `dbghelp.dll`. Does
/// nothing once that has succeeded.
pub(super) fn prepare() {
    static READY: Mutex<bool> = Mutex::new(false);
    let mut ready = READY.lock().unwrap_or_else(|e| e.into_inner());
    if !*ready {
        *ready = load_modules();
    }
}

fn load_modules() -> bool {
    let Some(_lock) = DbgHelpLock::acquire() else {
        return false;
    };
    // SAFETY: the lock is held, and the pseudo-handle of the process is always valid.
    unsafe {
        let process = GetCurrentProcess();
        SymSetOptions(SymGetOptions() | SYMOPT_DEFERRED_LOADS);
        // Without listing the modules, so that this can't fail for the reason above. It does
        // fail if the standard library (or the app) has been here before, which is fine.
        SymInitializeW(process, ptr::null(), FALSE);
        // Before any symbols are read, since a module's are looked for only once.
        search_program_folder(process);
        for _ in 0..ATTEMPTS {
            if SymRefreshModuleList(process) != FALSE {
                return true;
            }
            std::thread::yield_now();
        }
    }
    false
}

/// Has `dbghelp.dll` look for `.pdb` files next to the program: Rust programs
/// name theirs without a folder, and by default only the current directory
/// (and `_NT_SYMBOL_PATH`) is searched.
///
/// # Safety
///
/// The caller holds [`DbgHelpLock`] and `process` is initialized.
unsafe fn search_program_folder(process: HANDLE) {
    let Some(folder) = std::env::current_exe().ok().and_then(|exe| Some(exe.parent()?.to_str()?.to_owned())) else {
        return;
    };
    let mut buf = vec![0u16; 32 * 1024];
    // SAFETY: buf is writable for its length.
    let known = unsafe { SymGetSearchPathW(process, buf.as_mut_ptr(), buf.len() as u32) } != FALSE;
    let len = buf.iter().position(|&c| c == 0).unwrap_or(0);
    let mut path = if known { String::from_utf16_lossy(&buf[..len]) } else { ".".to_owned() };
    if path.split(';').any(|p| p == folder) {
        return;
    }
    if !path.is_empty() && !path.ends_with(';') {
        path.push(';');
    }
    path.push_str(&folder);
    let path = super::windows::wide(&path);
    // SAFETY: path is NUL-terminated.
    unsafe { SymSetSearchPathW(process, path.as_ptr()) };
}
