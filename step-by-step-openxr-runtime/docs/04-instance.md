# 4. The instance

> Yes, this was written using AI. No, it wasn't vibe-coded/one-shotted. It was created for myself, and built iteratively over time, as I learnt about each new concept. Chapters were edited often to flow better while I worked through them. Sorry about the AI-isms in the text, just get past it. :)

An instance is the application's connection to the runtime, and the root of everything else it creates. It is created once at startup, and it records who the application is, which OpenXR version it expects, and which extensions it wants enabled. The instance reports the systems it can drive, every other object in the API is created from it, and destroying it destroys them all.

In step 2 we answered the loader with a fake handle, and in step 3 we wrote the helpers the rest of the guide shares. Now we make the instance real: an object with actual state, a handle that cannot be confused with anything else, and the functions that the [Instance chapter of the specification](https://registry.khronos.org/OpenXR/specs/1.1/html/xrspec.html#instance) requires. At the end, an application creates an instance, reads our name and version, asks for strings, and destroys the instance cleanly.

## The instance object

First the type. At the top of `src/instance.rs`:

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
    pub app_name: String,
    pub app_version: u32,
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

`INSTANCES` is the first registry in the crate, and `exists` is what lets the dispatcher and every function in this chapter reject a handle we never handed out. `LazyLock` creates the map on first use, so it is there before any application can call in.

Two things to notice about the struct.

It stores what the application asked for, as owned Rust values, not as the pointers the application passed in. Pointers into `XrInstanceCreateInfo` are only valid for the duration of the call, and the application is free to reuse that memory the moment we return.

The `#[allow(dead_code)]` is required right now because nothing reads `engine_name` or `enabled_extensions` yet. They exist because the instance is supposed to record the creation parameters, and the chapters that need them are coming.

We also need two constants in `src/lib.rs`, next to `SUPPORTED_API_VERSION`:

```rust
/// The name and version applications see in `XrInstanceProperties`.
pub const RUNTIME_NAME: &str = "demo-runtime";
pub const RUNTIME_VERSION: xr::Version = xr::Version::new(0, 1, 0);
```

!!! Tip

    The runtime version is not the OpenXR version. `runtimeName` and `runtimeVersion` say who implements the API, and applications show them in their settings and bug reports. Give it a version you can bump, and log it at startup.

## Creating an instance

`xrCreateInstance` is where most of the validation in this chapter happens. In order:

```rust
pub unsafe extern "system" fn create_instance(
    create_info: *const xr::InstanceCreateInfo,
    instance: *mut xr::Instance,
) -> xr::Result {
    if create_info.is_null() || instance.is_null() {
        return xr::Result::ERROR_VALIDATION_FAILURE;
    }
    unsafe { *instance = xr::Instance::NULL };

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

    let app_info = &create_info.application_info;
    let app_name = unsafe { utils::read_string(&app_info.application_name) };
    if app_name.is_empty() {
        log::error!("xrCreateInstance: the application name must not be empty");
        return xr::Result::ERROR_NAME_INVALID;
    }
    let engine_name = unsafe { utils::read_string(&app_info.engine_name) };

    // We report OpenXR 1.0 for now, so an application asking for 1.1 has to be turned away.
    let requested_version = app_info.api_version;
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
        app_name,
        app_info.application_version,
        requested_version,
        engine_name,
        app_info.engine_version,
        extensions,
    );

    let handle = INSTANCES.insert(Instance {
        app_name,
        app_version: app_info.application_version,
        engine_name,
        engine_version: app_info.engine_version,
        api_version: requested_version,
        enabled_extensions: extensions,
    });
    unsafe { *instance = xr::Instance::from_raw(handle) };
    xr::Result::SUCCESS
}
```

Three habits are worth taking from this function.

First, the output handle is cleared before anything else can fail. Applications check the return code, but a handle left over from an uninitialised variable is a bug waiting to happen, and clearing it costs nothing.

Second, `type` is checked before any other field is read. It is the only field the specification lets us trust before validating: if it says `XR_TYPE_INSTANCE_CREATE_INFO`, the rest of the layout is the one we compiled against.

Third, the checks happen in the order the specification lists the errors, and each one is answered with its own code. Returning `XR_ERROR_VALIDATION_FAILURE` for everything is common in unfinished runtimes and makes debugging an application impossible, because the application cannot tell which of its inputs was wrong.

!!! Warning "Tech Debt"

    Two pieces of valid usage are deliberately not implemented yet. The `next` chain on `XrInstanceCreateInfo` carries platform and extension structures such as `XrDebugUtilsMessengerCreateInfoEXT`; since no extension can be enabled, there is nothing to walk. And nothing limits the number of live instances: the specification allows `XR_ERROR_LIMIT_REACHED`, but requires support for it.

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

The application calls this function to find out what it is running on.

## Enumerating extensions

`xrEnumerateInstanceExtensionProperties` is the first function in the guide that returns a list, and lists in OpenXR use the same pattern everywhere. The application calls the function twice: once with a capacity of zero to learn the count, and once with a buffer big enough to hold the entries.

```rust
pub unsafe extern "system" fn enumerate_instance_extension_properties(
    layer_name: *const c_char,
    capacity: u32,
    count: *mut u32,
    properties: *mut xr::ExtensionProperties,
) -> xr::Result {
    if count.is_null() {
        return xr::Result::ERROR_VALIDATION_FAILURE;
    }

    // Extensions belong to the runtime or to an API layer. We only report our own, so asking
    // about a layer is an error rather than an empty list.
    if !layer_name.is_null() {
        return xr::Result::ERROR_API_LAYER_NOT_PRESENT;
    }

    let total = SUPPORTED_EXTENSIONS.len();
    unsafe { *count = total as u32 };

    // capacity == 0 is an app asking for the count
    if capacity == 0 {
        return xr::Result::SUCCESS;
    }
    if properties.is_null() {
        return xr::Result::ERROR_VALIDATION_FAILURE;
    }

    if (capacity as usize) < total {
        return xr::Result::ERROR_SIZE_INSUFFICIENT;
    }

    for (index, extension) in SUPPORTED_EXTENSIONS.iter().enumerate() {
        let entry = unsafe { &mut *properties.add(index) };
        entry.ty = xr::ExtensionProperties::TYPE;
        entry.next = std::ptr::null_mut();
        entry.extension_version = 1;
        utils::write_string(&mut entry.extension_name, extension);
    }

    xr::Result::SUCCESS
}
```

The count is written in both passes, which is what the [two-call idiom](https://registry.khronos.org/OpenXR/specs/1.1/html/xrspec.html#fundamentals-buffer-size-parameters) requires. A capacity that is too small returns `XR_ERROR_SIZE_INSUFFICIENT`.

`layerName` is the reason this function looks fussier than it needs to be. Extensions can come from the runtime or from an API layer, and we ship no layers, so any non-null layer name is answered with `XR_ERROR_API_LAYER_NOT_PRESENT`. That is also why we return zero extensions today: the graphics chapters will put `XR_KHR_vulkan_enable` and friends into `SUPPORTED_EXTENSIONS`, and the function will start reporting them without further changes.

`xrEnumerateApiLayerProperties` is the third function an application may call before it has an instance. It goes in when we implement API layers.

## Checking the handle in the string functions

In step 3 we wrote `xrResultToString` and `xrStructureTypeToString` in `src/dispatch.rs`, with the instance handle left unread because there was no registry to check it against. Now there is. In both functions, rename `_instance` to `instance` and add the check below the null buffer test:

```rust
    if buffer.is_null() {
        return xr::Result::ERROR_VALIDATION_FAILURE;
    }
    if !instance::exists(instance) {
        return xr::Result::ERROR_HANDLE_INVALID;
    }
```

## Filling in the dispatch table

The two pre-instance functions stay as they are. The rest goes into a second table in `src/dispatch.rs`, next to `pre_instance_function`:

```rust
/// Everything else needs a live instance. Functions are added here as chapters implement them.
fn instance_function(name: &str) -> Option<xr::pfn::VoidFunction> {
    table!(
        name,
        "xrGetInstanceProcAddr" => get_instance_proc_addr,
        "xrDestroyInstance" => instance::destroy_instance,
        "xrGetInstanceProperties" => instance::get_instance_properties,
        "xrResultToString" => result_to_string,
        "xrStructureTypeToString" => structure_type_to_string,
    )
}
```

and the tail of `get_instance_proc_addr` becomes:

```rust
    // NULL is not in the registry, so one check covers "no instance" and "not our instance".
    if instance == xr::Instance::NULL || !instance::exists(instance) {
        return xr::Result::ERROR_HANDLE_INVALID;
    }

    let Some(found) = instance_function(name) else {
        return xr::Result::ERROR_FUNCTION_UNSUPPORTED;
    };

    unsafe { *function = Some(found) };
    xr::Result::SUCCESS
```

The order matters. Names that work without an instance are answered first, so an application that calls `xrEnumerateInstanceExtensionProperties` with a valid instance still gets the pointer. Only then do we reject a null or foreign handle, and only then do we ask the instance table.

The two string functions need no module prefix, because they live in `dispatch.rs` itself. `xrGetInstanceProcAddr` is in the table as well, which it was not in step 2. The loader never asks for it, because it already has the pointer from the negotiation, but an application that resolves its own functions calls it with a valid instance and expects an answer.

## Build and test

Time to run something. This script creates an instance, asks it for the runtime name, converts a few values to strings, and destroys the instance. Save it as `test.py` next to `Cargo.toml`, replacing the three-line version from step 2:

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

Then build it and run `test.py` again, with `XR_RUNTIME_JSON` still pointing at the manifest as described in [step 2](02-scaffolding.md#build-and-test):

```bash
cargo build
python test.py
```

You should see your runtime's log lines and then:

```
runtime: demo-runtime 0.1.0
result: XR_SUCCESS
result: XR_ERROR_RUNTIME_FAILURE
structure type: XR_INSTANCE_CREATE_INFO
ok
```

## Rules that will matter later

A few things about the instance are easy to get wrong once sessions and swapchains arrive.

- **`xrDestroyInstance` must be externally synchronized.** The specification puts that requirement on the application. Our registry tolerates concurrent calls anyway, but the application is not allowed to destroy an instance while another thread is inside a call on it.
- **An instance can be lost, not just destroyed.** If the runtime cannot continue, every non-destroy function has to return `XR_ERROR_INSTANCE_LOST` from then on, and the application is expected to destroy its instance and start again. Nothing can go wrong badly enough to lose an instance yet; once the runtime depends on a device or another process, that changes.
- **Several instances may exist at once.** Applications do this when they use more than one runtime feature set, or when they restart. The map handles it, and the only shared state is the handle counter.
- **Handles of different types share no meaning.** An `xr::Instance` value must never be accepted where an `XrSession` is expected. Each type has its own registry, so a value that belongs to another type is simply not in this map and is rejected with `XR_ERROR_HANDLE_INVALID`. The shared counter is what makes that safe rather than lucky: no live value is ever in two registries at once, so a wrong-type handle cannot pass by accident.

## What is still missing

The instance now behaves like an OpenXR object, but an application that wants to show something on a headset cannot get past `xrGetSystem`. The next chapter adds `xrGetSystem`, so an application can pick a system, and `xrPollEvent`, so the runtime can tell it what is happening. Sessions are created against both.
