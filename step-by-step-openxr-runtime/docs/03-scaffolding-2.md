# 3. Scaffolding, part 2

> Yes, this was written using AI. No, it wasn't vibe-coded/one-shotted. It was created for myself, and built iteratively over time, as I learnt about each new concept. Chapters were edited often to flow better while I worked through them. Sorry about the AI-isms in the text, just get past it. :)

In the previous step, the loader found our library, negotiated with it, and got a fake instance handle back. Before the instance becomes a real object, this step adds the three pieces of shared code that every chapter after it leans on: a registry that maps handles to objects, helpers for the fixed-size string arrays OpenXR passes around, and the name lookups behind `xrResultToString` and `xrStructureTypeToString`.

Most of it goes into a new file, `src/utils.rs`. The two string functions are entry points, so they join `xrGetInstanceProcAddr` in `src/dispatch.rs`. Nothing here is reachable from an application yet, so this step ends with a build alone. The next chapter puts all of it to work.

## The shared file

Add the module to `src/lib.rs`, next to `dispatch` and `instance`:

```rust
mod utils;
```

Then create `src/utils.rs`. It starts with these imports, which cover everything in this step:

```rust
use std::collections::HashMap;
use std::ffi::{CStr, c_char};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use openxr_sys as xr;
```

## Handles

Every OpenXR object is referred to by a 64-bit handle, and the specification says nothing about what is inside one. Two rules follow. The runtime has to tell its own handles apart, so a stale or made-up handle can be rejected with `XR_ERROR_HANDLE_INVALID`. And handle values must not be reused, so that an old handle can never silently point at a new object.

A registry does both. Add it below the imports:

```rust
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
```

A boxed pointer cast to `u64` would be simpler, and it is a common shortcut, but it makes a stale handle indistinguishable from a live one after the allocator reuses the address. A counter plus a map costs one hash lookup per call and gives us a real answer to "is this handle mine".

Objects live behind `Arc` so a lookup can drop the lock and keep working. Most OpenXR functions are free-threaded, so several application threads can be inside calls on the same object, and a function must not hold the registry lock for its whole duration.

The counter has to be shared by every registry, not kept inside one. Section 2.11 of the [specification](https://registry.khronos.org/OpenXR/specs/1.1/html/xrspec.html#handles) is explicit: handles that have not been destroyed are unique for a given application process. If each type counted on its own, the first instance and the first session would both be 1, and the application could pass one where the other is expected. One static counter for the process makes every value belong to exactly one live object, whatever its type.

The counter starts at one, so the first handle is 1. Zero is `XR_NULL_HANDLE`, and `get` and `remove` refuse it explicitly.

!!! Note

    Later chapters add one registry per object type: instances in the next step, then sessions, spaces, swapchains and actions. All of them draw from `NEXT_HANDLE`. System ids and paths are atoms rather than handles, so they are numbered separately and have their own rules.

## Strings

OpenXR passes short strings in fixed-size arrays, not pointers, and always with a terminator. Three helpers cover every case: `read_string` for one array, `read_string_list` for an array of pointers, and `write_string` for writing into an array. They belong below the registry, in the same file:

```rust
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
```

!!! Warning "Tech Debt"

    `from_utf8_lossy` means a broken string from the application becomes a broken string in our log instead of a crash. The specification says names are UTF-8, so a stricter runtime would reject one that is not with `XR_ERROR_NAME_INVALID`. Nothing breaks in the meantime, so the check is left out for now.

## The two string functions

Applications put result codes and structure types into log messages, and the specification gives them two functions instead of letting them invent their own names: `xrResultToString` and `xrStructureTypeToString`. They are ordinary entry points, so they go at the end of `src/dispatch.rs`.

First give `src/dispatch.rs` access to the string helper, next to its other imports:

```rust
use crate::utils;
```

Then the two functions:

```rust
/// Writes the literal name of a result code into `buffer`.
///
/// The application guarantees that `buffer` holds `XR_MAX_RESULT_STRING_SIZE` bytes.
pub unsafe extern "system" fn result_to_string(
    _instance: xr::Instance,
    value: xr::Result,
    buffer: *mut c_char,
) -> xr::Result {
    if buffer.is_null() {
        return xr::Result::ERROR_VALIDATION_FAILURE;
    }

    // openxr-sys knows the name of every value in the API and prints the number when it has none.
    let debug = format!("{value:?}");
    let text = if debug.starts_with(|ch: char| ch.is_ascii_digit() || ch == '-') {
        if value.into_raw() >= 0 {
            format!("XR_UNKNOWN_SUCCESS_{debug}")
        } else {
            format!("XR_UNKNOWN_FAILURE_{debug}")
        }
    } else {
        format!("XR_{debug}")
    };

    let buffer = unsafe { std::slice::from_raw_parts_mut(buffer, xr::MAX_RESULT_STRING_SIZE) };
    utils::write_string(buffer, &text);
    xr::Result::SUCCESS
}

/// Writes the literal name of a structure type into `buffer`.
///
/// The application guarantees that `buffer` holds `XR_MAX_STRUCTURE_NAME_SIZE` bytes.
pub unsafe extern "system" fn structure_type_to_string(
    _instance: xr::Instance,
    value: xr::StructureType,
    buffer: *mut c_char,
) -> xr::Result {
    if buffer.is_null() {
        return xr::Result::ERROR_VALIDATION_FAILURE;
    }

    let debug = format!("{value:?}");
    let text = if debug.starts_with(|ch: char| ch.is_ascii_digit() || ch == '-') {
        format!("XR_UNKNOWN_STRUCTURE_TYPE_{debug}")
    } else {
        format!("XR_{debug}")
    };

    let buffer = unsafe { std::slice::from_raw_parts_mut(buffer, xr::MAX_STRUCTURE_NAME_SIZE) };
    utils::write_string(buffer, &text);
    xr::Result::SUCCESS
}
```

The names come from `openxr-sys`. It generates a `Debug` implementation for every enum-like type in the API, listing the name of each value it knows. For a value it does not know, it prints the number instead. That is the distinction the specification asks for: a known value returns its literal name with an `XR_` prefix, and an unknown one returns `XR_UNKNOWN_SUCCESS_`, `XR_UNKNOWN_FAILURE_` or `XR_UNKNOWN_STRUCTURE_TYPE_` followed by the number.

The buffer arrives as a raw pointer, and the specification says it has room for `XR_MAX_RESULT_STRING_SIZE` bytes, or `XR_MAX_STRUCTURE_NAME_SIZE` for a structure type. So we turn it into a slice of exactly that length, and `utils::write_string` takes care of the terminator. A null buffer is a validation failure, the same as a null pointer anywhere else in the API.

Both functions take an instance handle as well. There is no instance registry yet, so the handle goes unread for now, which is what the leading underscore says. Step 4 is where it gets checked.

Nothing calls these yet, either. `xrGetInstanceProcAddr` in this crate has no table for instance functions, so it will never hand them out, and no application can reach them before step 4 adds a table and puts the two names in it.

## Build

```bash
cargo build
```

The build succeeds, with a warning for each unused helper: nothing in the crate calls `Registry`, `read_string` or the two string functions yet. That is expected at this point, and the warnings go away in the next step, when the instance starts using them.

There is nothing to run yet either. The loader only reaches this code once an application creates an instance, and that is what the test in the next step does.

## What is still missing

The instance is still a fake handle of `1`, and none of this new code can be reached from an application. Next step we replace the handle with a real object built on this registry, add the functions that make an instance usable, give the two string functions their handle check, and put them in the dispatch table.
