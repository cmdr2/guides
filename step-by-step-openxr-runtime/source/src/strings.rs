//! Helpers for the fixed-size, null-terminated strings OpenXR uses.
//!
//! Every string in the API has a maximum length and lives in a C array, not a pointer, so the
//! runtime has to copy into and out of buffers of known size.

use std::ffi::{CStr, c_char};

/// Reads a null-terminated string from a fixed-size array coming from the application.
///
/// The application promises a terminator, so the caller has to treat this as unsafe.
pub unsafe fn read<const N: usize>(array: &[c_char; N]) -> String {
    if array[0] == 0 {
        return String::new();
    }
    let c_string = unsafe { CStr::from_ptr(array.as_ptr()) };
    String::from_utf8_lossy(c_string.to_bytes()).into_owned()
}

/// Reads an array of `count` null-terminated strings, as used for extension and layer names.
pub unsafe fn read_list(names: *const *const c_char, count: u32) -> Vec<String> {
    if names.is_null() || count == 0 {
        return Vec::new();
    }
    (0..count as usize)
        .map(|i| {
            let name = unsafe { *names.add(i) };
            if name.is_null() {
                String::new()
            } else {
                let name = unsafe { CStr::from_ptr(name) };
                String::from_utf8_lossy(name.to_bytes()).into_owned()
            }
        })
        .collect()
}

/// Copies `text` into a buffer and always terminates it.
///
/// Longer text is truncated. That is what the specification asks for when the caller's buffer
/// is too small for the value we have.
pub fn write(buffer: &mut [c_char], text: &str) {
    let length = text.len().min(buffer.len().saturating_sub(1));
    for (i, byte) in text.as_bytes().iter().take(length).enumerate() {
        buffer[i] = *byte as c_char;
    }
    buffer[length] = 0;
}
