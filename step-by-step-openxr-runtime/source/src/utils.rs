//! Helpers shared by the rest of the crate: the handle registry, the string helpers and the
//! clock behind `XrTime`.

use std::collections::HashMap;
use std::ffi::{CStr, c_char};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Instant;

use openxr_sys as xr;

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

    /// Removes every object that matches, for the cascade when a parent is destroyed.
    pub fn remove_if(&self, mut matches: impl FnMut(&T) -> bool) {
        self.objects.lock().unwrap().retain(|_, object| !matches(object));
    }

    /// Removes every object that matches and hands it back, for cleanup that needs the object
    /// itself, such as freeing the textures a swapchain holds.
    pub fn remove_all(&self, mut matches: impl FnMut(&T) -> bool) -> Vec<Arc<T>> {
        let mut objects = self.objects.lock().unwrap();
        let handles: Vec<u64> = objects
            .iter()
            .filter(|(_, object)| matches(object))
            .map(|(handle, _)| *handle)
            .collect();
        handles
            .into_iter()
            .filter_map(|handle| objects.remove(&handle))
            .collect()
    }

    /// Every object that matches, copied out of the registry, for the calls that work on a whole
    /// collection. The lock is not held while the caller uses them.
    pub fn select(&self, mut matches: impl FnMut(&T) -> bool) -> Vec<Arc<T>> {
        self.objects
            .lock()
            .unwrap()
            .values()
            .filter(|object| matches(object))
            .cloned()
            .collect()
    }
}

/// Reads a null-terminated string from a fixed-size array.
///
/// The array must contain a terminator, so the caller has to treat this as unsafe.
pub unsafe fn read_string<const N: usize>(array: &[c_char; N]) -> String {
    if array[0] == 0 {
        return String::new();
    }
    let c_string = unsafe { CStr::from_ptr(array.as_ptr()) };
    String::from_utf8_lossy(c_string.to_bytes()).into_owned()
}

/// Reads `count` null-terminated strings from an array of pointers.
pub unsafe fn read_string_list(strings: *const *const c_char, count: u32) -> Vec<String> {
    if strings.is_null() || count == 0 {
        return Vec::new();
    }
    (0..count as usize)
        .map(|i| {
            let s = unsafe { *strings.add(i) };
            if s.is_null() {
                String::new()
            } else {
                let s = unsafe { CStr::from_ptr(s) };
                String::from_utf8_lossy(s.to_bytes()).into_owned()
            }
        })
        .collect()
}

/// Copies `text` into a buffer and always terminates it.
///
/// Text that does not fit is truncated.
pub fn write_string(buffer: &mut [c_char], text: &str) {
    let length = text.len().min(buffer.len().saturating_sub(1));
    for (i, byte) in text.as_bytes().iter().take(length).enumerate() {
        buffer[i] = *byte as c_char;
    }
    buffer[length] = 0;
}

// The clock behind `XrTime`.
//
// `XrTime` counts nanoseconds and never goes backwards. The point it counts from is ours to
// choose, as long as every time the runtime hands out comes from the same clock. Zero and
// negative times are not valid, and applications look a little way into the past for poses, so
// the clock starts one second in rather than at zero.

/// One second, in the nanoseconds `XrTime` counts.
///
/// This is the first value the clock reports, which leaves a second of history for anything that
/// looks back in time.
const START_OFFSET: i64 = 1_000_000_000;

static EPOCH: LazyLock<Instant> = LazyLock::new(Instant::now);

/// The current time, in nanoseconds since the runtime's epoch.
pub fn time_now() -> xr::Time {
    xr::Time::from_nanos(START_OFFSET + EPOCH.elapsed().as_nanos() as i64)
}
