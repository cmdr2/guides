//! Handle bookkeeping.
//!
//! OpenXR handles are opaque 64-bit values. The application must not be able to guess anything
//! from them, and an unknown handle has to be detected, so we keep a registry that maps
//! handles to objects. Handle 0 is `XR_NULL_HANDLE`, so the first real handle is 1.
//!
//! The specification requires handles that have not been destroyed to be unique for a whole
//! application process, not just within one type, so the counter that produces them is shared by
//! every registry.
//!
//! Later chapters add more of these registries: sessions, spaces, swapchains, actions.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

/// The next handle to hand out, shared by every registry in the process.
static NEXT_HANDLE: AtomicU64 = AtomicU64::new(1);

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
