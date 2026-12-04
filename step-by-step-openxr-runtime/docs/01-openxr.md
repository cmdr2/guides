# 1. OpenXR and the loader

Before writing code, it helps to know which part of OpenXR we are writing. The API has a client side and a server side, and they meet in two places: a JSON file and one function.

The reference for everything in this guide is the [OpenXR 1.1 specification](https://registry.khronos.org/OpenXR/specs/1.1/html/xrspec.html). Function pages are also published on their own, for example [`xrCreateInstance`](https://registry.khronos.org/OpenXR/specs/1.1/man/html/xrCreateInstance.html). Keep both open.

## Three pieces

An OpenXR application never talks to a headset directly. It talks to an OpenXR loader, and the loader talks to a runtime.

```
application  ->  loader  ->  runtime  ->  headset, driver, compositor
```

* **The application** is the game, the tool, the engine. It calls `xrCreateInstance`, `xrCreateSession`, `xrEndFrame` and so on. This is the side most documentation describes.
* **The loader** is a small library that applications link against. It is installed once, shares the machine with every runtime, and picks which runtime is active. It also inserts API layers between the application and the runtime, forwards calls, and merges what the layers report with what the runtime reports.
* **The runtime** is what this guide builds. Everything the application asks for lands here: creating objects, tracking poses, handing out swapchain images, deciding when a frame starts.

If you were writing an application, you would take the loader as a given. Because we write a runtime, the loader is the only client that matters: every call we get comes from it, and it will not be forgiving about wrong return codes or uninitialised structures.

!!! Note

	The OpenXR 1.1 specification is a superset of 1.0. A runtime that implements the 1.0 core is a valid runtime under 1.1, and applications written against 1.0 run unchanged on it. We start there and report OpenXR 1.0 until the 1.1 additions are implemented.

## How the loader finds a runtime

The choice of active runtime lives outside the API, in a JSON manifest file. The file is short:

```json
{
    "file_format_version": "1.0.0",
    "runtime": {
        "name": "oxr",
        "library_path": "./target/debug/oxr.dll"
    }
}
```

`library_path` is relative to the manifest, so a runtime can be loaded straight out of a build directory. The loader reads the manifest, opens the library it points to, and never looks at the rest of the file.

Where the loader looks for the manifest is platform specific:

* **Windows** reads `HKEY_LOCAL_MACHINE\SOFTWARE\Khronos\OpenXR\1` and uses the value of `ActiveRuntime`.
* **Linux** reads `openxr/1/active_runtime.<arch>.json`, then `active_runtime.json`, from the XDG config directories and `/etc/xdg`.
* **macOS** reads `/usr/local/share/openxr/1/active_runtime.<arch>.json`, then `active_runtime.json`.
* **Android** asks a content provider, which is out of scope for this guide.

For development, none of that matters. Setting `XR_RUNTIME_JSON` to the full path of a manifest overrides the whole discovery process, which is how we will test every chapter. The [loader documentation](https://registry.khronos.org/OpenXR/specs/1.1/loader.html) has the exact rules.

## How the loader talks to a runtime

Two functions connect them, and both are outside the application-facing API:

1. `xrNegotiateLoaderRuntimeInterface`. The loader looks this symbol up with `GetProcAddress` or `dlsym` and calls it. The runtime states which interface version and which API version it speaks, and hands back a pointer to `xrGetInstanceProcAddr`.
2. `xrGetInstanceProcAddr`. The loader asks for functions by name and gets a pointer back for each one. This is the same function applications use, and it is the only OpenXR symbol a runtime exports.

That is the whole interface. Everything else is ordinary OpenXR that the loader forwards. It also explains a rule you meet in [chapter 2](02-scaffolding.md): a runtime must not export the other OpenXR functions, because the application may have the loader loaded under the same names and the operating system would hand out the wrong one.

The negotiation structs and constants are defined in `openxr_loader_negotiation.h`, which is not part of the application API. The `openxr-sys` crate has them, so we never type them by hand.

## What a runtime has to provide

The specification is organised by object. So is this guide, roughly:

| Spec chapter | What lives there | Chapter |
| --- | --- | --- |
| [3. API Initialization](https://registry.khronos.org/OpenXR/specs/1.1/html/xrspec.html#api-initialization) | negotiation, `xrGetInstanceProcAddr` | [2. Scaffolding](02-scaffolding.md) |
| [4. Instance](https://registry.khronos.org/OpenXR/specs/1.1/html/xrspec.html#instance) | `XrInstance` lifecycle, properties, enum strings | [3. The instance](03-instance.md) |
| [5. System](https://registry.khronos.org/OpenXR/specs/1.1/html/xrspec.html#system) | form factors, `XrSystemId`, system properties | later |
| [6. Paths](https://registry.khronos.org/OpenXR/specs/1.1/html/xrspec.html#semantic-paths) | `XrPath`, the `/user/hand/left` tree | later |
| [7. Spaces](https://registry.khronos.org/OpenXR/specs/1.1/html/xrspec.html#spaces) | reference spaces, `xrLocateSpace` | later |
| [8. View configurations](https://registry.khronos.org/OpenXR/specs/1.1/html/xrspec.html#view_configurations) | eyes, per-view resolution | later |
| [9. Session](https://registry.khronos.org/OpenXR/specs/1.1/html/xrspec.html#session) | `XrSession`, the state machine, events | later |
| [10. Rendering](https://registry.khronos.org/OpenXR/specs/1.1/html/xrspec.html#rendering) | swapchains, frame loop, composition layers | later |
| [11. Input](https://registry.khronos.org/OpenXR/specs/1.1/html/xrspec.html#input) | actions, action sets, interaction profiles | later |

A useful way to read the specification as an implementor: every function has a *Valid Usage* block and a *Return Codes* block. Those two are the contract. Prose tells you why, Valid Usage tells you what to check, Return Codes tells you what to return when a check fails.

## Rules that apply everywhere

A few conventions come back in every chapter. Getting them right early saves a lot of debugging later.

* **Handles are opaque.** An `XrInstance`, `XrSession` or `XrSpace` is a 64-bit value with no meaning for the application. The runtime decides what it stands for, and has to notice when it is given a handle it never handed out.
* **Handles own their children.** Destroying an instance destroys every object created from it. Nothing is reference counted from the application's point of view.
* **Structures start with `type` and `next`.** The first field says which structure it is, the second chains extensions onto the call. A `type` that does not match is a validation failure, and a `next` chain may contain structures belonging to extensions that are not enabled.
* **Two-call enumeration.** Functions that return a list are called twice: once with a capacity of 0 to get the count, once with a buffer sized from that count.
* **Return codes are not suggestions.** `XR_SUCCESS` means the call did what the name says. `XR_ERROR_HANDLE_INVALID` means the handle is not yours. `XR_ERROR_VALIDATION_FAILURE` means the application passed something the specification does not allow. Applications branch on these.
* **Time is `XrTime`**, a signed 64-bit count of nanoseconds on a runtime-defined clock. It is not wall-clock time, and durations are a separate type for a reason.

## Running applications against your runtime

You need something on the application side. The quickest option is [pyopenxr](https://github.com/cmbruns/pyopenxr), a Python binding that ships the Khronos loader, so one install gives you both halves of the connection:

```bash
pip install openxr
```

Then point the loader at a runtime and run something:

```bash
# Linux
export XR_RUNTIME_JSON=$PWD/oxr.linux.json
python smoke_test.py
```

```powershell
# Windows PowerShell
$env:XR_RUNTIME_JSON = "$PWD\oxr.windows.json"
python smoke_test.py
```

The manifest names differ per platform because the library file names do. On macOS use `oxr.macos.json` with the same commands as on Linux.

!!! Note

	Nothing in that command works yet. The JSON manifest files are created in [chapter 2](02-scaffolding.md) and `smoke_test.py` in [chapter 3](03-instance.md). Until then there is no runtime to point the loader at.

The smallest useful application is a few lines. This one asks the loader which extensions exist and creates an instance:

```python
import xr

for extension in xr.enumerate_instance_extension_properties():
    print(extension.extension_name.decode())

instance = xr.create_instance(xr.InstanceCreateInfo())
print(xr.get_instance_properties(instance).runtime_name.decode())
xr.destroy_instance(instance)
```

The pyopenxr repository also contains a set of complete examples, from `runtime_name.py` (three lines) to a port of Khronos' [`hello_xr`](https://github.com/KhronosGroup/OpenXR-SDK-Source/tree/main/src/tests/hello_xr). They are ordinary OpenXR applications, so they run against any runtime, including ours once it does more than create an instance. Later chapters use them as the real test.

!!! Tip

	Set `XR_LOADER_DEBUG=all` when something goes wrong on the application side. The loader prints what it tried, which manifest it read, and which extension it could not find. It is the equivalent of the Vulkan validation layers, but for discovery and dispatch. Setting it to `none` turns loader errors off entirely, which is useful once your own logging is in place.

!!! Note

	The extensions and API layers an application sees are not necessarily yours. The loader merges what the installed API layers provide with what the runtime reports, so `XR_EXT_debug_utils` can appear in the list even though your runtime never mentioned it, because a validation or dump layer provides it. On a machine with no layers installed, the list is exactly what the runtime reports.

## Next

We start with the project, the manifest and the two loader-facing functions. The result does nothing useful yet, but the loader will load it, negotiate with it and let an application create an instance, and that is the foundation for everything after.
