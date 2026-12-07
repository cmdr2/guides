# 3. The instance

Last step we answered the loader with a fake handle. Now we make the instance real: an object with actual state, a handle that cannot be confused with anything else, and the functions that the [Instance chapter of the specification](https://registry.khronos.org/OpenXR/specs/1.1/html/xrspec.html#instance) requires. At the end, an application creates an instance, reads our name and version, asks for strings, and destroys the instance cleanly.

## Handles first

Every OpenXR object is referred to by a 64-bit handle, and the specification says nothing about what is inside one. Two rules follow. The runtime has to tell its own handles apart, so a stale or made-up handle can be rejected with `XR_ERROR_HANDLE_INVALID`. And handle values must not be reused, so that an old handle can never silently point at a new object.

A registry does both. Create `src/utils.rs` and start with the registry:

```rust
use std::collections::HashMap;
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
```

A boxed pointer cast to `u64` would be simpler, and it is a common shortcut, but it makes a stale handle indistinguishable from a live one after the allocator reuses the address. A counter plus a map costs one hash lookup per call and gives us a real answer to "is this handle mine".

Objects live behind `Arc` so a lookup can drop the lock and keep working. Most OpenXR functions are free-threaded, so several application threads can be inside calls on the same object, and a function must not hold the registry lock for its whole duration.

The counter has to be shared by every registry, not kept inside one. Section 2.11 of the [specification](https://registry.khronos.org/OpenXR/specs/1.1/html/xrspec.html#handles) is explicit: handles that have not been destroyed are unique for a given application process. If each type counted on its own, the first instance and the first session would both be 1, and the application could pass one where the other is expected. One static counter for the process makes every value belong to exactly one live object, whatever its type.

The counter starts at one, so the first handle is 1. Zero is `XR_NULL_HANDLE` and `get` and `remove` refuse it explicitly.

!!! Note

	Later chapters add one registry per object type: sessions, spaces, swapchains, actions. All of them draw from `NEXT_HANDLE`. System ids and paths are atoms rather than handles, so they are numbered separately and have their own rules.

## Strings

OpenXR passes short strings in fixed-size arrays, not pointers, and always with a terminator. Three helpers cover every case: `read_string` for one array, `read_string_list` for an array of pointers, and `write_string` for writing into an array. They belong next to the registry, in the same `src/utils.rs`, so the crate has one place for the small conversions every chapter needs. Add `use std::ffi::{CStr, c_char};` to the imports at the top of the file, and these three functions below the registry:

```rust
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
```

`from_utf8_lossy` means a broken string from the application becomes a broken string in our log instead of a crash. A stricter runtime could reject it with `XR_ERROR_NAME_INVALID`, and the specification does say names are UTF-8, but nothing breaks in the meantime.

## The instance object

Now the type itself. At the top of `src/instance.rs`:

```rust
use std::ffi::c_char;
use std::sync::LazyLock;

use openxr_sys as xr;
use xr::Handle;

use crate::utils::{self, Registry};
use crate::{RUNTIME_NAME, RUNTIME_VERSION, SUPPORTED_API_VERSION};

/// The extensions this runtime can enable. Empty until the graphics chapters add some.
const SUPPORTED_EXTENSIONS: &[&str] = &[];

/// Everything the runtime remembers about one instance.
///
/// Later chapters start reading these fields: the graphics code needs to know which extensions
/// were enabled, and sessions need the API version the application asked for.
#[derive(Debug)]
#[allow(dead_code)]
pub struct Instance {
    pub application_name: String,
    pub application_version: u32,
    pub engine_name: String,
    pub engine_version: u32,
    pub api_version: xr::Version,
    pub enabled_extensions: Vec<String>,
}

static INSTANCES: LazyLock<Registry<Instance>> = LazyLock::new(Registry::new);

/// Tells dispatch whether a handle belongs to us.
pub fn exists(instance: xr::Instance) -> bool {
    INSTANCES.get(instance.into_raw()).is_some()
}
```

Two things to notice.

The struct stores what the application asked for, as owned Rust values, not as the pointers the application passed in. Pointers into `XrInstanceCreateInfo` are only valid for the duration of the call, and the application is free to reuse that memory the moment we return.

The `#[allow(dead_code)]` is honest: nothing reads `engine_name` or `enabled_extensions` yet. They exist because the instance is supposed to record the creation parameters, and the chapters that need them are coming.

The alias earns its keep here, because two things in this file are called `Instance`. `xr::Instance` is the OpenXR handle, and `Instance` on its own is the struct we just defined. `Handle` is a trait rather than a type. It supplies `NULL`, `from_raw` and `into_raw` for every handle, so it has to be in scope.

We also need two constants in `src/lib.rs`, next to `SUPPORTED_API_VERSION`:

```rust
/// The name and version applications see in `XrInstanceProperties`.
pub const RUNTIME_NAME: &str = "demo-runtime";
pub const RUNTIME_VERSION: xr::Version = xr::Version::new(0, 1, 0);
```

And the new module, in `src/lib.rs`:

```rust
mod utils;
```

!!! Tip

	The runtime version is not the OpenXR version. `runtimeName` and `runtimeVersion` say who implements the API, and applications show them in their settings and bug reports. Give it a version you can bump, and log it at startup.

## Creating an instance

`xrCreateInstance` is where most of the validation in this chapter happens. In order:

```rust
pub unsafe extern "system" fn create_instance(
    create_info: *const xr::InstanceCreateInfo,
    instance_out: *mut xr::Instance,
) -> xr::Result {
    if create_info.is_null() || instance_out.is_null() {
        return xr::Result::ERROR_VALIDATION_FAILURE;
    }
    unsafe { *instance_out = xr::Instance::NULL };

    let create_info = unsafe { &*create_info };
    if create_info.ty != xr::InstanceCreateInfo::TYPE {
        log::error!("xrCreateInstance: unexpected type in XrInstanceCreateInfo");
        return xr::Result::ERROR_VALIDATION_FAILURE;
    }
    // No instance creation flags are defined yet, so a non-zero value can only be a mistake.
    if create_info.create_flags.into_raw() != 0 {
        log::error!("xrCreateInstance: XrInstanceCreateFlags must be 0");
        return xr::Result::ERROR_VALIDATION_FAILURE;
    }

    let application_info = &create_info.application_info;
    let application_name = unsafe { utils::read_string(&application_info.application_name) };
    if application_name.is_empty() {
        log::error!("xrCreateInstance: the application name must not be empty");
        return xr::Result::ERROR_NAME_INVALID;
    }
    let engine_name = unsafe { utils::read_string(&application_info.engine_name) };

    // We report OpenXR 1.0 for now, so an application asking for 1.1 has to be turned away.
    let requested_version = application_info.api_version;
    if requested_version.major() != SUPPORTED_API_VERSION.major()
        || requested_version.minor() > SUPPORTED_API_VERSION.minor()
    {
        log::error!(
            "xrCreateInstance: application asked for OpenXR {requested_version}, we implement {SUPPORTED_API_VERSION}"
        );
        return xr::Result::ERROR_API_VERSION_UNSUPPORTED;
    }

    // We do not implement any API layers, so we cannot honour a request for one.
    let layers = unsafe {
        utils::read_string_list(
            create_info.enabled_api_layer_names,
            create_info.enabled_api_layer_count,
        )
    };
    if let Some(layer) = layers.first() {
        log::error!("xrCreateInstance: API layer {layer} is not available");
        return xr::Result::ERROR_API_LAYER_NOT_PRESENT;
    }

    // Extensions are enabled at instance creation. Asking for one we do not have is an error,
    // not a warning: the application would call functions that do not exist later on.
    let extensions = unsafe {
        utils::read_string_list(
            create_info.enabled_extension_names,
            create_info.enabled_extension_count,
        )
    };
    for extension in &extensions {
        if !SUPPORTED_EXTENSIONS.contains(&extension.as_str()) {
            log::error!("xrCreateInstance: extension {extension} is not supported");
            return xr::Result::ERROR_EXTENSION_NOT_PRESENT;
        }
    }

    log::info!(
        "xrCreateInstance: \"{}\" {} (OpenXR {}), engine \"{}\" {}, extensions {:?}",
        application_name,
        application_info.application_version,
        application_info.api_version,
        engine_name,
        application_info.engine_version,
        extensions,
    );

    let instance = Instance {
        application_name,
        application_version: application_info.application_version,
        engine_name,
        engine_version: application_info.engine_version,
        api_version: requested_version,
        enabled_extensions: extensions,
    };

    let handle = INSTANCES.insert(instance);
    unsafe { *instance_out = xr::Instance::from_raw(handle) };
    xr::Result::SUCCESS
}
```

Three habits are worth taking from this function.

First, the output handle is cleared before anything else can fail. Applications check the return code, but a handle left over from an uninitialised variable is a bug waiting to happen, and clearing it costs nothing.

Second, `type` is checked before any other field is read. It is the only field the specification lets us trust before validating: if it says `XR_TYPE_INSTANCE_CREATE_INFO`, the rest of the layout is the one we compiled against.

Third, the checks happen in the order the specification lists the errors, and each one is answered with its own code. Returning `XR_ERROR_VALIDATION_FAILURE` for everything is common in unfinished runtimes and makes debugging an application impossible, because the application cannot tell which of its inputs was wrong.

Two pieces of valid usage are deliberately not implemented yet. The `next` chain on `XrInstanceCreateInfo` carries platform and extension structures such as `XrDebugUtilsMessengerCreateInfoEXT`; since no extension can be enabled, there is nothing to walk. And nothing limits the number of live instances: the specification allows `XR_ERROR_LIMIT_REACHED`, but requires support for at least one, and a map of instances costs us nothing.

!!! Note

	The loader checks enabled layers and extensions against our answers before it calls us, so an application that asks for `XR_KHR_vulkan_enable` today gets its error from the loader, not from this function. The checks stay here anyway: `xrCreateInstance` is also reachable through `xrGetInstanceProcAddr` from applications that resolve functions themselves, and a runtime should not depend on the loader to be correct.

## Destroying an instance

```rust
pub unsafe extern "system" fn destroy_instance(instance: xr::Instance) -> xr::Result {
    let Some(destroyed) = INSTANCES.remove(instance.into_raw()) else {
        return xr::Result::ERROR_HANDLE_INVALID;
    };
    log::debug!("xrDestroyInstance: {destroyed:?}");
    xr::Result::SUCCESS
}
```

Removing the entry is all that is needed, because everything the instance owns will hang off it once later chapters exist, and dropping the instance drops them. Handles the application still holds become invalid at the same moment, which is what the specification says: destroying a parent destroys all of its children.

`XR_ERROR_HANDLE_INVALID` for an unknown handle is not just politeness. An application that double-destroys an instance has a bug, and it should find out immediately rather than after the runtime has corrupted its own bookkeeping.

## Instance properties

```rust
pub unsafe extern "system" fn get_instance_properties(
    instance: xr::Instance,
    properties: *mut xr::InstanceProperties,
) -> xr::Result {
    if properties.is_null() {
        return xr::Result::ERROR_VALIDATION_FAILURE;
    }
    if !exists(instance) {
        return xr::Result::ERROR_HANDLE_INVALID;
    }

    let properties = unsafe { &mut *properties };
    if properties.ty != xr::InstanceProperties::TYPE {
        log::error!("xrGetInstanceProperties: unexpected type in XrInstanceProperties");
        return xr::Result::ERROR_VALIDATION_FAILURE;
    }

    properties.runtime_version = RUNTIME_VERSION;
    utils::write_string(&mut properties.runtime_name, RUNTIME_NAME);
    xr::Result::SUCCESS
}
```

This is the one function an application calls to find out what it is running on, so it also has to be the one place where the name is guaranteed to be filled in. The fields are written after the checks, so a failed call never leaves half a string behind.

## Enumerating extensions

`xrEnumerateInstanceExtensionProperties` is the first function in the guide that returns a list, and lists in OpenXR use the same pattern everywhere:

```rust
pub unsafe extern "system" fn enumerate_instance_extension_properties(
    layer_name: *const c_char,
    capacity: u32,
    count_out: *mut u32,
    properties: *mut xr::ExtensionProperties,
) -> xr::Result {
    if count_out.is_null() {
        return xr::Result::ERROR_VALIDATION_FAILURE;
    }

    // Extensions belong to the runtime or to an API layer. We only report our own, so asking
    // about a layer is an error rather than an empty list.
    if !layer_name.is_null() {
        return xr::Result::ERROR_API_LAYER_NOT_PRESENT;
    }

    let total = SUPPORTED_EXTENSIONS.len();
    unsafe { *count_out = total as u32 };

    // A capacity of zero is how applications ask how much room they need.
    if capacity == 0 {
        return xr::Result::SUCCESS;
    }
    if properties.is_null() {
        return xr::Result::ERROR_VALIDATION_FAILURE;
    }

    let count = (capacity as usize).min(total);
    for (index, extension) in SUPPORTED_EXTENSIONS.iter().take(count).enumerate() {
        let entry = unsafe { &mut *properties.add(index) };
        entry.ty = xr::ExtensionProperties::TYPE;
        entry.next = std::ptr::null_mut();
        entry.extension_version = 1;
        utils::write_string(&mut entry.extension_name, extension);
    }

    if (capacity as usize) < total {
        xr::Result::ERROR_SIZE_INSUFFICIENT
    } else {
        xr::Result::SUCCESS
    }
}
```

The count is written in both passes, which is what the [two-call idiom](https://registry.khronos.org/OpenXR/specs/1.1/html/xrspec.html#fundamentals-buffer-size-parameters) requires. A capacity that is too small still fills what fits and then returns `XR_ERROR_SIZE_INSUFFICIENT`, so an application that guessed wrong learns the real count from the same call.

`layerName` is the reason this function looks fussier than it needs to be. Extensions can come from the runtime or from an API layer, and we ship no layers, so any non-null layer name is answered with `XR_ERROR_API_LAYER_NOT_PRESENT`. That is also why we return zero extensions today: the graphics chapters will put `XR_KHR_vulkan_enable` and friends into `SUPPORTED_EXTENSIONS`, and the function will start reporting them without further changes.

Each entry has to have its `type` and `next` set. An application that walks the returned array and finds a structure type it does not recognise is entitled to skip it, and a zero there would look like an unknown structure.

`xrEnumerateApiLayerProperties` follows the same shape with nothing to report:

```rust
pub unsafe extern "system" fn enumerate_api_layer_properties(
    _capacity: u32,
    count_out: *mut u32,
    _properties: *mut xr::ApiLayerProperties,
) -> xr::Result {
    if count_out.is_null() {
        return xr::Result::ERROR_VALIDATION_FAILURE;
    }

    // This runtime ships no API layers. A loader is not allowed to call this function, but
    // applications can, so it still has to answer.
    unsafe { *count_out = 0 };
    xr::Result::SUCCESS
}
```

You will not see this one being called. The loader answers it itself, which is why the list of API layers an application sees contains the loader's layers and none of ours.

## Results and structure types as strings

Applications put result codes and structure types into log messages, and the specification gives them two functions instead of letting them invent their own names:

```rust
pub unsafe extern "system" fn result_to_string(
    instance: xr::Instance,
    value: xr::Result,
    buffer: *mut c_char,
) -> xr::Result {
    if buffer.is_null() {
        return xr::Result::ERROR_VALIDATION_FAILURE;
    }
    if !exists(instance) {
        return xr::Result::ERROR_HANDLE_INVALID;
    }

    let buffer = unsafe { std::slice::from_raw_parts_mut(buffer, xr::MAX_RESULT_STRING_SIZE) };
    utils::write_string(buffer, &result_name(value));
    xr::Result::SUCCESS
}
```

The same shape applies to `xrStructureTypeToString`, with `xr::MAX_STRUCTURE_NAME_SIZE` and `xr::StructureType`:

```rust
pub unsafe extern "system" fn structure_type_to_string(
    instance: xr::Instance,
    value: xr::StructureType,
    buffer: *mut c_char,
) -> xr::Result {
    if buffer.is_null() {
        return xr::Result::ERROR_VALIDATION_FAILURE;
    }
    if !exists(instance) {
        return xr::Result::ERROR_HANDLE_INVALID;
    }

    let buffer = unsafe { std::slice::from_raw_parts_mut(buffer, xr::MAX_STRUCTURE_NAME_SIZE) };
    utils::write_string(buffer, &structure_type_name(value));
    xr::Result::SUCCESS
}
```

The interesting part is where the names come from:

```rust
fn result_name(value: xr::Result) -> String {
    // openxr-sys knows the name of every result code and prints the number when it has no name.
    let debug = format!("{value:?}");
    if debug.starts_with(|character: char| character.is_ascii_digit() || character == '-') {
        if value.into_raw() >= 0 {
            format!("XR_UNKNOWN_SUCCESS_{debug}")
        } else {
            format!("XR_UNKNOWN_FAILURE_{debug}")
        }
    } else {
        format!("XR_{debug}")
    }
}

/// Same idea as [`result_name`], for structure types.
fn structure_type_name(value: xr::StructureType) -> String {
    let debug = format!("{value:?}");
    if debug.starts_with(|character: char| character.is_ascii_digit() || character == '-') {
        format!("XR_UNKNOWN_STRUCTURE_TYPE_{debug}")
    } else {
        format!("XR_{debug}")
    }
}
```

`openxr-sys` generates a `Debug` implementation for every enum-like type in the API, listing the name of each value it knows. For a value it does not know, it prints the number instead. That distinction is exactly what the specification asks for: a known value returns its literal name with an `XR_` prefix, and an unknown one returns `XR_UNKNOWN_SUCCESS_`, `XR_UNKNOWN_FAILURE_` or `XR_UNKNOWN_STRUCTURE_TYPE_` followed by the number.

Both functions require a valid instance, so they cannot be used before `xrCreateInstance`, even though the name of `XR_SUCCESS` does not depend on the instance. The specification asks for an instance handle, and applications always have one by the time they have a result to print.

## Filling in the dispatch table

The three pre-instance functions stay as they are. The rest goes into a second table in `src/dispatch.rs`, next to `pre_instance_function`:

```rust
/// Everything else needs a live instance. Functions are added here as chapters implement them.
fn instance_function(name: &str) -> Option<xr::pfn::VoidFunction> {
    table!(
        name,
        "xrGetInstanceProcAddr" => get_instance_proc_addr,
        "xrDestroyInstance" => instance::destroy_instance,
        "xrGetInstanceProperties" => instance::get_instance_properties,
        "xrResultToString" => instance::result_to_string,
        "xrStructureTypeToString" => instance::structure_type_to_string,
    )
}
```

and the tail of `get_instance_proc_addr` becomes:

```rust
    if instance == xr::Instance::NULL {
        return xr::Result::ERROR_HANDLE_INVALID;
    }
    if !instance::exists(instance) {
        return xr::Result::ERROR_HANDLE_INVALID;
    }

    match instance_function(name) {
        Some(found) => {
            unsafe { *function = Some(found) };
            xr::Result::SUCCESS
        }
        None => xr::Result::ERROR_FUNCTION_UNSUPPORTED,
    }
```

The order matters. Names that work without an instance are answered first, so an application that calls `xrEnumerateInstanceExtensionProperties` with a valid instance still gets the pointer. Only then do we reject a null handle, and only then do we ask the instance table.

`xrGetInstanceProcAddr` is in the table as well, which it was not in the previous step. The loader never asks for it, because it already has the pointer from the negotiation, but an application that resolves its own functions calls it with a valid instance and expects an answer.

A handle that is not null but not ours returns `XR_ERROR_HANDLE_INVALID`. The specification calls the result undefined for that case, which leaves us free to choose the most useful answer, and an application that passes a garbage handle wants to know.

A name we do not implement returns `XR_ERROR_FUNCTION_UNSUPPORTED`. Note that this is also what an extension function must return when its extension was not enabled for this instance; keeping one code path for "unknown name" and "known name, extension not enabled" is fine as long as we do not hand out a pointer.

## Build and test

Time to run something. This script creates an instance, asks it for the runtime name, converts a few values to strings, and destroys the instance. Save it as `smoke_test.py` next to `Cargo.toml`:

```python
import ctypes

import xr

instance = xr.create_instance(xr.InstanceCreateInfo())

properties = xr.get_instance_properties(instance)
print("runtime:", properties.runtime_name.decode(), properties.runtime_version)

buffer = (ctypes.c_char * 64)()

xr.result_to_string(instance, xr.Result.SUCCESS, buffer)
print("result:", buffer.value.decode())

xr.result_to_string(instance, xr.Result.ERROR_RUNTIME_FAILURE, buffer)
print("result:", buffer.value.decode())

xr.structure_type_to_string(instance, xr.StructureType.INSTANCE_CREATE_INFO, buffer)
print("structure type:", buffer.value.decode())

xr.destroy_instance(instance)
print("ok")
```

Then build and run it from the crate root. On Linux:

```bash
cargo build
XR_RUNTIME_JSON=$PWD/demo-runtime.linux.json python smoke_test.py
```

On Windows, in PowerShell:

```powershell
cargo build
$env:XR_RUNTIME_JSON = "$PWD\demo-runtime.windows.json"
python smoke_test.py
```

On macOS, use `demo-runtime.macos.json` and the Linux command.

You should see your runtime's log lines and then:

```
runtime: demo-runtime 0.1.0
result: XR_SUCCESS
result: XR_ERROR_RUNTIME_FAILURE
structure type: XR_INSTANCE_CREATE_INFO
ok
```

Now try an error path that only the runtime can catch. The loader does not know which OpenXR versions we implement, so an application asking for 1.1 has to get its answer from us:

```python
import xr

info = xr.InstanceCreateInfo()
info.application_info.api_version = xr.Version(1, 1, 0)
try:
    xr.create_instance(info)
except xr.ApiVersionUnsupportedError:
    print("OpenXR 1.1 is rejected")
```

The exception comes from the return code, and our log shows why:

```
[ERROR demo_runtime::instance] xrCreateInstance: application asked for OpenXR 1.1.0, we implement 1.0.0
OpenXR 1.1 is rejected
```

Not every check in `xrCreateInstance` is reachable this way, and that is worth knowing. The loader validates `XrInstanceCreateInfo` before it calls down, and it checks requested extensions against the list we report, so an empty application name or a request for `XR_KHR_vulkan_enable` is rejected by the loader and never arrives here. The checks stay in our code because a runtime cannot assume the loader in front of it is a good one.

!!! Tip

	To exercise the rest of the validation, call the entry points directly. Call `xrNegotiateLoaderRuntimeInterface` from a small test program, use the `xrGetInstanceProcAddr` it returns to ask for `xrCreateInstance`, and call it with structures you built by hand. That is exactly the call sequence the loader performs, it takes around sixty lines, and it is the only way to test how the runtime behaves with input the loader would never pass on.

## Rules that will matter later

A few things about the instance are easy to get wrong once sessions and swapchains arrive.

* **`xrDestroyInstance` must be externally synchronized.** The specification puts that requirement on the application. Our registry tolerates concurrent calls anyway, but the application is not allowed to destroy an instance while another thread is inside a call on it.
* **An instance can be lost, not just destroyed.** If the runtime cannot continue, every non-destroy function has to return `XR_ERROR_INSTANCE_LOST` from then on, and the application is expected to destroy its instance and start again. Nothing can go wrong badly enough to lose an instance yet; once the runtime depends on a device or another process, that changes.
* **Several instances may exist at once.** Applications do this when they use more than one runtime feature set, or when they restart. The map handles it, and the only shared state is the handle counter.
* **Handles of different types share no meaning.** An `xr::Instance` value must never be accepted where an `XrSession` is expected. Each type has its own registry, so a value that belongs to another type is simply not in this map and is rejected with `XR_ERROR_HANDLE_INVALID`. The shared counter is what makes that safe rather than lucky: no live value is ever in two registries at once, so a wrong-type handle cannot pass by accident.

## What is still missing

The instance now behaves like an OpenXR object, but an application that wants to show something on a headset cannot get past `xrGetSystem`. That is the next chapter: form factors, system properties, and the `XrSystemId` that everything else is created against.
