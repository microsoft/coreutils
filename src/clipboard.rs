// Licensed under the MIT License.

use std::io;
use std::time::Duration;

use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::System::DataExchange::{CloseClipboard, OpenClipboard};

pub fn with_clipboard<T>(owner: HWND, action: impl FnOnce() -> io::Result<T>) -> io::Result<T> {
    // Another application may briefly have the clipboard open.
    let mut retries = 5;
    // SAFETY: The caller supplies a live owner window, or NULL for reads.
    while unsafe { OpenClipboard(owner) } == 0 {
        if retries == 0 {
            return Err(io::Error::last_os_error());
        }
        retries -= 1;
        std::thread::sleep(Duration::from_millis(10));
    }

    let result = action();
    // SAFETY: This thread opened the clipboard and has released its data.
    if unsafe { CloseClipboard() } == 0 && result.is_ok() {
        return Err(io::Error::last_os_error());
    }
    result
}
