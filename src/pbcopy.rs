// Licensed under the MIT License.

use std::io;
use std::ptr;

use clap::Command;
use uucore::Args;
use uucore::error::{FromIo as _, UResult};
use windows_sys::Win32::Foundation::{GlobalFree, HGLOBAL};
use windows_sys::Win32::System::DataExchange::{EmptyClipboard, SetClipboardData};
use windows_sys::Win32::System::Memory::{GHND, GlobalAlloc, GlobalLock, GlobalUnlock};
use windows_sys::Win32::System::Ole::CF_UNICODETEXT;
use windows_sys::Win32::UI::WindowsAndMessaging::{CreateWindowExW, DestroyWindow, HWND_MESSAGE};
use windows_sys::w;

pub fn uu_app() -> Command {
    Command::new("pbcopy")
        .version(env!("CARGO_PKG_VERSION"))
        .about("Copy UTF-8 text from standard input to the Windows clipboard")
        .after_help("LF is converted to CRLF. Empty input replaces the clipboard with empty text.")
}

#[uucore::main(no_signals)]
pub fn uumain<T: Args>(args: T) -> UResult<()> {
    uucore::clap_localization::handle_clap_result_with_exit_code(uu_app(), args, 2)?;
    let data = read_text(io::stdin().lock()).map_err_context(|| "cannot read input".to_string())?;
    write_clipboard(&data).map_err_context(|| "cannot write clipboard".to_string())
}

fn read_text(mut input: impl io::Read) -> io::Result<Vec<u16>> {
    let mut text = String::new();
    input.read_to_string(&mut text)?;
    if text.contains('\0') {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "input contains a NUL character",
        ));
    }

    const CR: u16 = b'\r' as u16;
    const LF: u16 = b'\n' as u16;
    let mut wide = Vec::with_capacity(text.len() + 1);
    for unit in text.encode_utf16() {
        if unit == LF && wide.last() != Some(&CR) {
            wide.push(CR);
        }
        wide.push(unit);
    }
    wide.push(0);
    Ok(wide)
}

// We own the movable buffer until SetClipboardData succeeds.
struct ClipboardData(HGLOBAL);

impl Drop for ClipboardData {
    fn drop(&mut self) {
        // SAFETY: Only untransferred allocations reach this destructor.
        unsafe { GlobalFree(self.0) };
    }
}

impl ClipboardData {
    fn new(text: &[u16]) -> io::Result<Self> {
        // SAFETY: GHND requests movable, zero-initialized storage for the entire
        // slice, including its terminator. Only this thread locks it.
        unsafe {
            let handle = GlobalAlloc(GHND, size_of_val(text));
            if handle.is_null() {
                return Err(io::Error::last_os_error());
            }
            let data = Self(handle);
            let dest = GlobalLock(handle).cast::<u16>();
            if dest.is_null() {
                return Err(io::Error::last_os_error());
            }
            ptr::copy_nonoverlapping(text.as_ptr(), dest, text.len());
            // The last successful unlock returns zero with NO_ERROR.
            if GlobalUnlock(handle) != 0 {
                return Err(io::Error::other("clipboard buffer is still locked"));
            }
            let error = io::Error::last_os_error();
            if error.raw_os_error() != Some(0) {
                return Err(error);
            }
            Ok(data)
        }
    }

    fn publish(self) -> io::Result<()> {
        // SAFETY: Called with the clipboard open and a live owner window.
        unsafe {
            if EmptyClipboard() == 0 || SetClipboardData(CF_UNICODETEXT.into(), self.0).is_null() {
                return Err(io::Error::last_os_error());
            }
        }
        std::mem::forget(self);
        Ok(())
    }
}

fn write_clipboard(text: &[u16]) -> io::Result<()> {
    // Finish all fallible preparation before replacing the previous contents.
    let data = ClipboardData::new(text)?;
    // SAFETY: Use the predefined STATIC class for a message-only owner.
    // A NULL owner would cause SetClipboardData to fail after EmptyClipboard.
    let owner = unsafe {
        CreateWindowExW(
            0,
            w!("STATIC"),
            ptr::null(),
            0,
            0,
            0,
            0,
            0,
            HWND_MESSAGE,
            ptr::null_mut(),
            ptr::null_mut(),
            ptr::null(),
        )
    };
    if owner.is_null() {
        return Err(io::Error::last_os_error());
    }
    let result = crate::clipboard::with_clipboard(owner, || data.publish());
    // SAFETY: This thread created the window and published the data immediately.
    unsafe { DestroyWindow(owner) };
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unicode_and_line_endings() {
        for (input, expected) in [
            ("", ""),
            ("שלום🙂\nשלום🙂", "שלום🙂\r\nשלום🙂"),
            ("a\rb\r\nc\n\n", "a\rb\r\nc\r\n\r\n"),
            ("a\r\r\nb\r", "a\r\r\nb\r"),
        ] {
            let data = read_text(input.as_bytes()).unwrap();
            assert_eq!(data, expected.encode_utf16().chain([0]).collect::<Vec<_>>());
        }
    }

    #[test]
    fn reject_invalid_text() {
        for input in [b"a\0b".as_slice(), b"a\xff"] {
            assert_eq!(
                read_text(input).unwrap_err().kind(),
                io::ErrorKind::InvalidData
            );
        }
    }
}
