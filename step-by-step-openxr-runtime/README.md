# OpenXR Runtime, step-by-step

📖 Read it online: **https://cmdr2.github.io/guides/step-by-step-openxr-runtime/**

Write an OpenXR runtime in Rust, starting from an empty folder. Each chapter adds code to the crate, explains what the runtime is being asked to do, and ends with a build and a test that runs against the Khronos OpenXR loader.

By the end you have a runtime that the loader loads, that applications create instances on, and that returns the error codes the specification asks for instead of crashing.

The guide lives in `docs/`. Preview and build it with [Zensical](https://zensical.org/):

```bash
cd step-by-step-openxr-runtime
zensical serve   # live preview on http://localhost:8000
zensical build   # static build in site/
```

The crate the guide produces is in `source/`. To run it without following along:

```bash
cd source
cargo build
XR_RUNTIME_JSON=$PWD/demo-runtime.linux.json python test.py
```

On macOS use `demo-runtime.macos.json`, and on Windows set the variable from PowerShell. The test application needs `pip install openxr`, which brings the Khronos loader with it.
