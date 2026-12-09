# 2. Scaffolding

> Yes, this was written using AI. No, it wasn't vibe-coded/one-shotted. It was created for myself, and built iteratively over time, as I learnt about each new concept. Chapters were edited often to flow better while I worked through them. Sorry about the AI-isms in the text, just get past it. :)

In this step we build the smallest thing the OpenXR loader accepts: a shared library that exports one function, negotiates with the loader, and hands out entry points through `xrGetInstanceProcAddr`. At the end you can run an OpenXR application and watch it create an instance. The instance is a fake, and every other call returns `XR_ERROR_FUNCTION_UNSUPPORTED`. [Step 3](03-scaffolding-2.md) adds the shared helpers, and [step 4](04-instance.md) makes the instance real.

## The crate

Every chapter adds to the same crate, so create it first. Make a folder called `source` and initialise a library crate in it:

```bash
mkdir source
cd source
cargo init --lib --name demo-runtime
```

`cargo init` works on the current folder, so the crate root is `source/`, the package is called `demo-runtime`, and `src/lib.rs` is where the code goes.

All paths in the rest of the guide are relative to `source/`, and the library ends up in `source/target/debug/`.

The one thing that has to change in `Cargo.toml` is the crate type. A runtime is a shared library that the loader opens at runtime, so we build a `cdylib`:

```toml
[package]
name = "demo-runtime"
version = "0.1.0"
edition = "2024"

[lib]
crate-type = ["cdylib"]

[dependencies]
env_logger = "0.11"
log = "0.4"
openxr-sys = "0.14"
```

We've also added a few dependencies. `openxr-sys` gives us every OpenXR type, constant and function pointer signature, generated from the official registry. It has no default features enabled, so nothing is linked and nothing is exported; we only use its definitions. That matters, because a runtime must not pull in the loader.

With `crate-type = ["cdylib"]`, `cargo build` writes a single file: `target/debug/demo_runtime.dll` on Windows, `target/debug/libdemo_runtime.so` on Linux, `target/debug/libdemo_runtime.dylib` on macOS. Only functions marked with `#[unsafe(no_mangle)]` end up in the symbol table, which is exactly what we want. The hyphen in the package name becomes an underscore in the file name, so the manifest below points at `demo_runtime.dll`.

!!! Note

	Edition 2024 requires `#[unsafe(no_mangle)]` instead of `#[no_mangle]`, because exporting a symbol is an unsafe operation: it creates a name that anything else in the process can call with an arbitrary signature.

## The manifest

The loader does not search for libraries. It reads a JSON manifest that names one. Save this as `demo-runtime.windows.json` next to `Cargo.toml`:

```json
{
    "file_format_version": "1.0.0",
    "runtime": {
        "name": "demo-runtime",
        "library_path": "./target/debug/demo_runtime.dll"
    }
}
```

`library_path` is relative to the manifest file, which keeps the build directory self contained. The `name` field is optional and only used by tools that let a user pick a runtime; it is not the name applications see in `XrInstanceProperties`, which we choose ourselves in [step 4](04-instance.md).

The three platforms name the library differently, so create one manifest per platform you care about. `demo-runtime.linux.json` is the same file with the Linux library:

```json
{
    "file_format_version": "1.0.0",
    "runtime": {
        "name": "demo-runtime",
        "library_path": "./target/debug/libdemo_runtime.so"
    }
}
```

and `demo-runtime.macos.json` uses `./target/debug/libdemo_runtime.dylib`.

The loader finds a manifest in the Windows registry, in the XDG config directories on Linux, or in `/usr/local/share/openxr/1` on macOS. On any of them, the `XR_RUNTIME_JSON` environment variable overrides discovery, so nothing has to be installed while we develop.

!!! Warning

	`file_format_version` is the version of the manifest format, not of OpenXR. The only value the loader accepts today is `"1.0.0"`.

## The negotiation function

Create `src/lib.rs`:

```rust
mod dispatch;
mod instance;

use std::mem::size_of;
use std::sync::Once;

use openxr_sys as xr;

/// The version we report for now. Our target is OpenXR 1.1, but we only claim
/// a version once its features exist. Patch versions do not matter for negotiation.
pub const SUPPORTED_API_VERSION: xr::Version = xr::Version::new(1, 0, 0);

#[unsafe(no_mangle)]
pub unsafe extern "system" fn xrNegotiateLoaderRuntimeInterface(
    loader_info: *const xr::NegotiateLoaderInfo,
    runtime_request: *mut xr::NegotiateRuntimeRequest,
) -> xr::Result {
    init_logging();

    if loader_info.is_null() || runtime_request.is_null() {
        return xr::Result::ERROR_VALIDATION_FAILURE;
    }
    let loader_info = unsafe { &*loader_info };
    let runtime_request = unsafe { &mut *runtime_request };

    let layout_mismatch = loader_info.struct_type != xr::LoaderInterfaceStructs::LOADER_INFO
        || loader_info.struct_version as usize != xr::LOADER_INFO_STRUCT_VERSION
        || loader_info.struct_size != size_of::<xr::NegotiateLoaderInfo>()
        || runtime_request.struct_type != xr::LoaderInterfaceStructs::RUNTIME_REQUEST
        || runtime_request.struct_version as usize != xr::RUNTIME_INFO_STRUCT_VERSION
        || runtime_request.struct_size != size_of::<xr::NegotiateRuntimeRequest>();
    if layout_mismatch {
        log::error!("loader passed negotiation structures we do not understand");
        return xr::Result::ERROR_INITIALIZATION_FAILED;
    }

    let interface_version = xr::CURRENT_LOADER_RUNTIME_VERSION as u32;
    if !(loader_info.min_interface_version..=loader_info.max_interface_version).contains(&interface_version) {
        return xr::Result::ERROR_INITIALIZATION_FAILED;
    }

    if !api_version_in_range(
        loader_info.min_api_version,
        loader_info.max_api_version,
        SUPPORTED_API_VERSION,
    ) {
        return xr::Result::ERROR_INITIALIZATION_FAILED;
    }

    runtime_request.runtime_interface_version = interface_version;
    runtime_request.runtime_api_version = SUPPORTED_API_VERSION;
    runtime_request.get_instance_proc_addr = Some(dispatch::get_instance_proc_addr);

    log::info!("negotiated with the loader, OpenXR {SUPPORTED_API_VERSION}");
    xr::Result::SUCCESS
}

/// Checks `candidate` against an inclusive version range, ignoring patch versions.
fn api_version_in_range(min: xr::Version, max: xr::Version, candidate: xr::Version) -> bool {
    let (min, max, candidate) = (
        (min.major(), min.minor()),
        (max.major(), max.minor()),
        (candidate.major(), candidate.minor()),
    );
    min <= candidate && candidate <= max
}
```

This is the only function the loader looks up by name, and the only one we export. Everything else it needs comes from the pointer we store in `get_instance_proc_addr`.

Three checks happen before we agree. The first is about layout: the loader tells us how big the structs it is about to pass are, so we compare `struct_type`, `struct_version` and `struct_size` against what we compiled against. If they differ, we would be reading fields that are not there.

The second is the interface version. There is only one version so far (`XR_CURRENT_LOADER_RUNTIME_VERSION`, which is 1), but the loader tells us the range it supports, so we check that ours is inside it rather than assuming.

The third is the API version. The loader supports a range, we implement one version, and the ranges have to overlap. Patch versions are ignored here, which is why the helper compares major and minor only.

!!! Warning "Tech Debt"

	The runtime reports OpenXR 1.0, not the 1.1 this guide targets. 1.1 is a superset of 1.0, so a 1.0 runtime is valid under both, and reporting 1.1 before the 1.1-only functions exist would send applications looking for entry points we do not have. `SUPPORTED_API_VERSION` becomes `xr::Version::new(1, 1, 0)` in the chapter that adds those functions, and nothing else changes.

## Logging

The loader calls us before it calls anything else, so this is the place to set up logging:

```rust
static LOGGER: Once = Once::new();

fn init_logging() {
    LOGGER.call_once(|| {
        env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info"))
            .format_timestamp_millis()
            .init();
    });
}
```

`default_filter_or("info")` means we log without any setup, and `RUST_LOG=debug` or `RUST_LOG=demo_runtime=trace` turns up the detail. A global logger can only be installed once per process, so `Once` guards against a second instance, or against an application that installs its own logger first.

!!! Tip

	Logging to stderr from inside a runtime is unusual in production but very useful while building one. You see the order in which the loader and the application call you, which is often the fastest way to find where a session or a frame loop went wrong.

## The dispatch table

`src/dispatch.rs` holds `xrGetInstanceProcAddr` and the names it knows:

```rust
use std::ffi::c_char;

use openxr_sys as xr;
use xr::Handle;

use crate::instance;

/// Turns a function pointer into the untyped pointer the API hands out.
unsafe fn untyped(pointer: *const ()) -> xr::pfn::VoidFunction {
    unsafe { std::mem::transmute(pointer) }
}

macro_rules! table {
    ($name:expr, $( $string:literal => $function:path ),* $(,)?) => {
        match $name {
            $( $string => Some(unsafe { untyped($function as *const ()) }), )*
            _ => None,
        }
    };
}

fn pre_instance_function(name: &str) -> Option<xr::pfn::VoidFunction> {
    table!(
        name,
        "xrEnumerateInstanceExtensionProperties" => instance::enumerate_instance_extension_properties,
        "xrCreateInstance" => instance::create_instance,
    )
}

pub unsafe extern "system" fn get_instance_proc_addr(
    instance: xr::Instance,
    name: *const c_char,
    function: *mut Option<xr::pfn::VoidFunction>,
) -> xr::Result {
    if name.is_null() || function.is_null() {
        return xr::Result::ERROR_VALIDATION_FAILURE;
    }
    // Start from "nothing found" so a lookup that fails part way through cannot leave a stale
    // pointer behind.
    unsafe { *function = None };

    let name = unsafe { std::ffi::CStr::from_ptr(name) };
    let Ok(name) = name.to_str() else {
        return xr::Result::ERROR_VALIDATION_FAILURE;
    };

    if let Some(found) = pre_instance_function(name) {
        unsafe { *function = Some(found) };
        return xr::Result::SUCCESS;
    }
    if instance == xr::Instance::NULL {
        return xr::Result::ERROR_HANDLE_INVALID;
    }
    xr::Result::ERROR_FUNCTION_UNSUPPORTED
}
```

Every OpenXR function is declared in `openxr-sys::pfn` with its exact signature, but the API hands out pointers as `PFN_xrVoidFunction`, a pointer to a function taking no arguments. That is deliberate: the loader gets one type for everything and casts it back to the signature from the specification. In Rust that cast is `transmute` from one code pointer to another, which is fine as long as the name we answer with matches the function we hand out. If it does not, the application will call a function with the wrong arguments and the process ends somewhere unrelated.

!!! Warning "Tech Debt"

	`xrEnumerateApiLayerProperties` is missing from the pre-instance table. This runtime ships no API layers, so there is nothing to report yet, and an application that resolves the function gets `XR_ERROR_FUNCTION_UNSUPPORTED`. It goes in when the guide implements API layers.

The loader calls `xrEnumerateInstanceExtensionProperties` while it is setting up `xrCreateInstance`, and it will call `xrCreateInstance` itself. Everything else needs an instance, and since we have none yet, we return `XR_ERROR_FUNCTION_UNSUPPORTED`. A null handle for any other name is `XR_ERROR_HANDLE_INVALID`, straight from the table in the [specification](https://registry.khronos.org/OpenXR/specs/1.1/html/xrspec.html#api-initialization-function-pointers).

!!! Note

	`xrGetInstanceProcAddr` itself is missing from the table in this step. The loader already has it, from the negotiation, so it never asks for it by name. Step 4 adds it back for applications that resolve functions themselves.

## The bare minimum behind those names

`xrCreateInstance` will fail if the runtime cannot answer `xrEnumerateInstanceExtensionProperties`, because the loader checks that every extension the application asked for exists. So even the smallest runtime has to answer both. Create `src/instance.rs`:

```rust
use std::ffi::c_char;

use openxr_sys as xr;
use xr::Handle;

pub unsafe extern "system" fn create_instance(
    create_info: *const xr::InstanceCreateInfo,
    instance: *mut xr::Instance,
) -> xr::Result {
    if create_info.is_null() || instance.is_null() {
        return xr::Result::ERROR_VALIDATION_FAILURE;
    }
    log::warn!("xrCreateInstance: not implemented yet, handing out a fake handle");
    unsafe { *instance = xr::Instance::from_raw(1) };
    xr::Result::SUCCESS
}

pub unsafe extern "system" fn enumerate_instance_extension_properties(
    _layer_name: *const c_char,
    _capacity: u32,
    count: *mut u32,
    _properties: *mut xr::ExtensionProperties,
) -> xr::Result {
    if count.is_null() {
        return xr::Result::ERROR_VALIDATION_FAILURE;
    }
    unsafe { *count = 0 };
    xr::Result::SUCCESS
}
```

The fake handle is `1`. Applications must treat handles as opaque, so a small number is legal, and it will be replaced by a real object in [step 4](04-instance.md).

Answering "no extensions" is correct, not a placeholder. A runtime that only implements the core has exactly zero extensions to report, and a new runtime really does implement none. The graphics chapters are where this list starts growing.

## Build and test

```bash
cargo build
```

Now write a three-line application. Save it as `test.py` next to `Cargo.toml`:

```python
import xr

instance = xr.create_instance(xr.InstanceCreateInfo())
print("instance:", instance)
```

Point the loader at your manifest and run it. On Linux:

```bash
export XR_RUNTIME_JSON=$PWD/demo-runtime.linux.json
python test.py
```

On Windows, in PowerShell:

```powershell
$env:XR_RUNTIME_JSON = "$PWD\demo-runtime.windows.json"
python test.py
```

On macOS, use `demo-runtime.macos.json` and the Linux command.

You should see two log lines from your runtime and a handle from the application:

```
[INFO  demo_runtime] negotiated with the loader, OpenXR 1.0.0
[WARN  demo_runtime::instance] xrCreateInstance: not implemented yet, handing out a fake handle
instance: <xr.Instance handle at 0x1>
```

That is the whole point of this step. The loader found your manifest, opened your library, negotiated, built a dispatch table from your answers, and used it.

If nothing happens at all, the loader did not find the manifest. Run with `XR_LOADER_DEBUG=all` to see which path it tried. If you get a load error mentioning a missing entry point, the symbol name or the calling convention is wrong: the export has to be `xrNegotiateLoaderRuntimeInterface` and it has to be `extern "system"`.

!!! Tip

	Worth checking once: list the exported symbols of the library. `nm -D target/debug/libdemo_runtime.so | grep xr` on Linux, or `dumpbin /exports target\debug\demo_runtime.dll` on Windows, should show `xrNegotiateLoaderRuntimeInterface` and no other OpenXR function.

!!! Warning

	Do not mark any other OpenXR function with `#[unsafe(no_mangle)]`. If your library exports `xrCreateInstance`, the application's own copy of the loader may end up calling yours instead of its own, and the failure looks like a crash inside the loader rather than a symbol clash.

## What is still missing

Everything except instance creation. The next step adds the shared code that all of it needs, a registry for handles and a few string helpers, and step 4 turns the fake handle into a real object with the validation the specification asks for.
