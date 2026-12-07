//! Helpers shared by the rest of the crate.

use std::collections::HashMap;
use std::ffi::{CStr, c_char};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

/// The next handle to hand out, shared by every registry in the process.
static NEXT_HANDLE: AtomicU64 = AtomicU64::new(1);

/// Maps handles to objects, so a handle we did not hand out can be rejected.
pub struct Registry<T> {
    objects: Mutex<HashMap<u64, Arc<T>>>,
}

impl<T> Registry<T> {
    pub fn new() -> Self {
        Self {
            objects: Mutex::new(HashMap::new()),
        }
    }

    /// Stores the object and returns the handle applications will use to refer to it.
    pub fn insert(&self, object: T) -> u64 {
        // One counter for every type of object, so no two live handles are ever equal.
        // Handles are never reused, so a stale handle can never point at a newer object.
        let handle = NEXT_HANDLE.fetch_add(1, Ordering::Relaxed);
        self.objects.lock().unwrap().insert(handle, Arc::new(object));
        handle
    }

    pub fn get(&self, handle: u64) -> Option<Arc<T>> {
        if handle == 0 {
            return None;
        }
        self.objects.lock().unwrap().get(&handle).cloned()
    }

    /// Removes the object from the registry. Whoever holds an `Arc` to it keeps it alive.
    pub fn remove(&self, handle: u64) -> Option<Arc<T>> {
        if handle == 0 {
            return None;
        }
        self.objects.lock().unwrap().remove(&handle)
    }
}

/// Reads a null-terminated string from a fixed-size array coming from the application.
///
/// The application promises a terminator, so the caller has to treat this as unsafe.
pub unsafe fn read_string<const N: usize>(array: &[c_char; N]) -> String {
    if array[0] == 0 {
        return String::new();
    }
    let c_string = unsafe { CStr::from_ptr(array.as_ptr()) };
    String::from_utf8_lossy(c_string.to_bytes()).into_owned()
}

/// Reads an array of `count` null-terminated strings, as used for extension and layer names.
pub unsafe fn read_string_list(names: *const *const c_char, count: u32) -> Vec<String> {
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
pub fn write_string(buffer: &mut [c_char], text: &str) {
    let length = text.len().min(buffer.len().saturating_sub(1));
    for (i, byte) in text.as_bytes().iter().take(length).enumerate() {
        buffer[i] = *byte as c_char;
    }
    buffer[length] = 0;
}
