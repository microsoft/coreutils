// Licensed under the MIT License.

use std::io::{self, Write as _};
use std::ptr;
use std::time::Duration;

use clap::Command;
use uucore::Args;
use uucore::error::{FromIo as _, UResult};
use windows_sys::Win32::System::DataExchange::{
    CloseClipboard, GetClipboardData, IsClipboardFormatAvailable, OpenClipboard,
};
use windows_sys::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};
use windows_sys::Win32::System::Ole::CF_UNICODETEXT;

pub fn uu_app() -> Command {
    Command::new("pbpaste")
        .version(env!("CARGO_PKG_VERSION"))
        .about("Write plain text from the Windows clipboard to standard output")
        .after_help("Output is UTF-8 with CRLF converted to LF. No final newline is added.")
}

#[uucore::main(no_signals)]
pub fn uumain<T: Args>(args: T) -> UResult<()> {
    uucore::clap_localization::handle_clap_result_with_exit_code(uu_app(), args, 2)?;

    // Release the clipboard before a slow pipe can block us.
    let text = read_clipboard().map_err_context(|| "cannot read clipboard".to_string())?;
    let mut out = io::stdout().lock();
    out.write_all(text.as_bytes())?;
    out.flush()?;
    Ok(())
}

fn read_clipboard() -> io::Result<String> {
    // Another application may briefly have the clipboard open.
    let mut retries = 5;
    // SAFETY: Reading does not require an owner window.
    while unsafe { OpenClipboard(ptr::null_mut()) } == 0 {
        if retries == 0 {
            return Err(io::Error::last_os_error());
        }
        retries -= 1;
        std::thread::sleep(Duration::from_millis(10));
    }

    let result = read_open_clipboard();
    // SAFETY: This thread opened the clipboard and has released its data.
    if unsafe { CloseClipboard() } == 0 && result.is_ok() {
        return Err(io::Error::last_os_error());
    }
    result
}

fn read_open_clipboard() -> io::Result<String> {
    let format = u32::from(CF_UNICODETEXT);
    // SAFETY: The clipboard stays open while the system-owned handle is in use.
    unsafe {
        if IsClipboardFormatAvailable(format) == 0 {
            return Ok(String::new());
        }
        let handle = GetClipboardData(format);
        if handle.is_null() {
            return Err(io::Error::last_os_error());
        }
        let bytes = GlobalSize(handle);
        if bytes == 0 {
            return Err(io::Error::last_os_error());
        }
        let data = GlobalLock(handle).cast::<u16>();
        if data.is_null() {
            return Err(io::Error::last_os_error());
        }

        let text = decode_text(data, bytes / size_of::<u16>());
        GlobalUnlock(handle);
        text
    }
}

/// # Safety
/// `data` must point to a locked buffer of `capacity` UTF-16 units,
/// readable through the first NUL or the end of the buffer.
unsafe fn decode_text(data: *const u16, capacity: usize) -> io::Result<String> {
    // GlobalSize can include unused space after the terminator.
    let len = (0..capacity)
        .find(|&i| unsafe { *data.add(i) == 0 })
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "unterminated clipboard text"))?;
    // SAFETY: Only the initialized prefix before the NUL is borrowed.
    let units = unsafe { std::slice::from_raw_parts(data, len) };
    let text =
        String::from_utf16(units).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    if text.contains("\r\n") {
        Ok(text.replace("\r\n", "\n"))
    } else {
        Ok(text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decode(data: &[u16]) -> io::Result<String> {
        // SAFETY: The slice is valid for the entire call.
        unsafe { decode_text(data.as_ptr(), data.len()) }
    }

    #[test]
    fn unicode_and_line_endings() {
        for (input, expected) in [
            ("", ""),
            ("שלום🙂\r\nשלום🙂", "שלום🙂\nשלום🙂"),
            ("a\rb\nc\r\n\r\n", "a\rb\nc\n\n"),
            ("end\0ignored", "end"),
        ] {
            let data: Vec<_> = input.encode_utf16().chain([0]).collect();
            assert_eq!(decode(&data).unwrap(), expected);
        }
    }

    #[test]
    fn invalid_clipboard_text() {
        for data in [&[][..], &[65], &[0xd800, 0]] {
            assert_eq!(decode(data).unwrap_err().kind(), io::ErrorKind::InvalidData);
        }
    }
}
