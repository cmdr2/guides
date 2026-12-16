# OpenXR Runtime, step-by-step

An OpenXR application never talks to a headset directly. It calls the loader, the loader picks a runtime, and the runtime does the actual talking.

This is a step-by-step guide to writing that runtime in Rust, from scratch. It starts with an empty crate and a JSON file, and each chapter ends with a library that the [Khronos OpenXR loader](https://registry.khronos.org/OpenXR/specs/1.1/loader.html) loads, negotiates with, and that you can test with an ordinary OpenXR application.

The [OpenXR 1.1 specification](https://registry.khronos.org/OpenXR/specs/1.1/html/xrspec.html) is the reference for everything here: every rule, error code and structure layout comes from it. Functions are also published as separate pages, for example [`xrCreateInstance`](https://registry.khronos.org/OpenXR/specs/1.1/man/html/xrCreateInstance.html).

## What you write

The runtime side of the OpenXR API: dispatch, instances, validation, handles, the session state machine, swapchains, spaces, paths, input, and the graphics bindings.

The parts that are not specific to a runtime come from crates:

- [openxr-sys](https://docs.rs/openxr-sys) for the `Xr` types, constants and function pointer signatures, generated from the OpenXR registry.
- [log](https://docs.rs/log) and [env_logger](https://docs.rs/env_logger) so you can see the order in which the loader and the application call you.

The loader itself is not written here, and neither is an application. Applications are used as tests. [Chapter 1](01-openxr.md) covers how the three fit together and how the loader discovers a runtime.

## Chapters

- [1. OpenXR and the loader](01-openxr.md) - the application, loader and runtime split, how the loader discovers a runtime, and the two functions that connect them.

### Scaffolding

- [2. Scaffolding](02-scaffolding.md) - the crate, the runtime manifest, runtime negotiation, the dispatch table, and a first instance that does nothing.
- [3. Scaffolding, part 2](03-scaffolding-2.md) - the shared helpers: a registry that maps handles to objects, string conversion for the fixed-size arrays, and the two `ToString` functions, waiting to be wired up.

### State management

- [4. The instance](04-instance.md) - `xrCreateInstance` validation, destroy, instance properties, extension enumeration, and the result and structure type string functions.
- [5. The system and the event queue](05-system.md) - form factors, `XrSystemId`, the clock behind `XrTime`, and the queue behind `xrPollEvent`.
- [6. The session](06-session.md) - creating a session against a system, the session state machine, and the events it reports.
- [7. View configurations](07-view-configurations.md) - what a system can render, how many views each configuration has, and what size they should be.
- [8. The frame loop](08-frame-loop.md) - the three functions an application calls every frame, the throttle behind them, and the order they have to happen in.

### Graphics

- [9. Graphics](09-graphics.md) - the graphics binding, the OpenGL extension, and the handful of OpenGL calls the runtime needs to make textures and read them back.
- [10. Swapchains](10-swapchains.md) - the images the runtime creates for the application to draw into, what a sub-image is, and the acquire, wait and release lifecycle.
- [11. The first pixels](11-first-pixels.md) - reading the released images at the end of the frame and writing them out as PNG files.

Next are spaces and projection layers, paths, input, and a compositor that puts the frames in front of the user.

## Following along

Chapter 2 creates the folder the rest of the guide works in, `source/`, and every later chapter adds to it. Read the chapters in order, and type the code rather than copying it. It is slower, but it makes you look at the details that go wrong later, such as structure types, handle checks and lengths.

Use your favorite AI as much as you want alongside the guide. Ask it about anything that is unclear, or any doubt you have about how an OpenXR runtime works. Try to make sure you understand what the code actually does, and asking questions is a fast way to get there.

Chapter 3 adds the shared helpers and has nothing to run yet, so it ends with a build alone. From chapter 4 on, every chapter ends with the same two commands:

```bash
cargo build
XR_RUNTIME_JSON=$PWD/demo-runtime.linux.json python test.py
```

On Windows, use `demo-runtime.windows.json` and set the variable from PowerShell:

```powershell
$env:XR_RUNTIME_JSON = "$PWD\demo-runtime.windows.json"
```

On macOS, use `demo-runtime.macos.json` and the Linux command.

## What you need

- Rust 1.85 or newer, for edition 2024.
- Python 3 and [`pip install openxr`](https://pypi.org/project/openxr/), which installs [pyopenxr](https://github.com/cmbruns/pyopenxr) together with the Khronos OpenXR loader. That is the application side used for testing, so no headset and no C++ toolchain are needed. From [chapter 9](09-graphics.md) on, the test application also needs `pip install glfw PyOpenGL` for its OpenGL context and its drawing.
- Windows, Linux or macOS. The runtime code is platform neutral; only the manifest paths differ, and `XR_RUNTIME_JSON` works the same on all three. On Linux the runtime links against `libGL`, so the GL development package has to be installed to build it.
