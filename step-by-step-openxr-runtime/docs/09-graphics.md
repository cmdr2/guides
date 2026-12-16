# 9. Graphics

Every chapter so far has been plumbing. There is an instance, a system, a session, a view configuration, and a [frame loop](08-frame-loop.md) that turns at the right rate but does nothing with the frame. This is where the runtime starts to deal with pictures.

An application cannot render into nothing. It needs two things from the runtime: a graphics API to draw with, and images of the right size to draw into. This chapter adds the API. The session picks it when it is created, in a graphics binding on `xrCreateSession`'s `next` chain, and the runtime has to be able to create textures in that API and read them back. The images themselves are the [next chapter](10-swapchains.md), which adds swapchains.

OpenGL may seem like an odd choice, since it isn't the preferred choice nowadays, and macOS deprecated it years ago. But it is also the only API that works on Windows, Linux, and macOS with the same code, and is simple and can hand the runtime a drawable texture in three lines of code. That is more than enough to get started. We'll add more graphics APIs in later chapters.

## Specifying the graphics API

The graphics API is specified when the application creates its session. `xrCreateSession` takes an `XrSessionCreateInfo`, and its `next` chain carries a graphics binding structure: `XrGraphicsBindingOpenGLWin32KHR`, `XrGraphicsBindingOpenGLXlibKHR`, `XrGraphicsBindingOpenGLXcbKHR` or `XrGraphicsBindingOpenGLWaylandKHR`. Everything the runtime creates afterwards is in that API's terms, which is why the choice cannot be changed later in that session.

The binding belongs to the `XR_KHR_opengl_enable` extension, so an application has to enable it when it creates its instance. Add it to the instance's extension list in `src/instance.rs`:

```rust
/// The extensions this runtime can enable.
const SUPPORTED_EXTENSIONS: &[&str] = &["XR_KHR_opengl_enable"];
```

The extension also defines one function, `xrGetOpenGLGraphicsRequirementsKHR`, which answers the lowest and highest OpenGL version the runtime can work with. Applications call it before they create a session (if that extension is supported), and expect the runtime to implement it, if supported.

## The graphics state

Create `src/graphics.rs`:

```rust
//! The graphics API the application renders with.
//!
//! `xrCreateSession` takes a graphics binding in its `next` chain, and every image the runtime
//! hands out afterwards is in that API's terms: a texture for OpenGL, an `MTLTexture` for Metal, a
//! `VkImage` for Vulkan. This runtime knows one API, OpenGL, which works on Windows, Linux and
//! macOS.
//!
//! The module also holds the handful of OpenGL calls that API needs.

use std::ffi::c_void;

use openxr_sys as xr;

use crate::system;

/// The graphics API a session renders with.
#[derive(Clone, Copy, Debug)]
pub enum Graphics {
    OpenGl,
}

/// Reads the graphics binding out of the chain `xrCreateSession` was given.
///
/// Only the structure type matters here. Each binding also carries the handles behind the
/// application's context, and a runtime that composites on another thread needs them to make that
/// context current. This runtime reads the textures on the application's own thread, where its
/// context is already current, so the handles would have nothing to do.
pub fn detect(next: *const c_void) -> Graphics {
    let mut next = next.cast::<xr::BaseInStructure>();
    unsafe {
        while !next.is_null() {
            let found = matches!(
                (*next).ty,
                xr::StructureType::GRAPHICS_BINDING_OPENGL_WIN32_KHR
                    | xr::StructureType::GRAPHICS_BINDING_OPENGL_XLIB_KHR
                    | xr::StructureType::GRAPHICS_BINDING_OPENGL_XCB_KHR
                    | xr::StructureType::GRAPHICS_BINDING_OPENGL_WAYLAND_KHR
            );
            if found {
                log::debug!("xrCreateSession: OpenGL graphics binding {:?}", (*next).ty);
                return Graphics::OpenGl;
            }
            log::debug!("xrCreateSession: ignoring structure {:?}", (*next).ty);
            next = (*next).next;
        }
    }

    // macOS has no OpenGL graphics binding structure in OpenXR. An application there that renders
    // with OpenGL has nothing to put in the chain, so an empty chain defaults to OpenGL.
    log::debug!("xrCreateSession: no graphics binding, assuming OpenGL");
    Graphics::OpenGl
}

pub unsafe extern "system" fn get_open_gl_graphics_requirements(
    instance: xr::Instance,
    system_id: xr::SystemId,
    requirements: *mut xr::GraphicsRequirementsOpenGLKHR,
) -> xr::Result {
    if requirements.is_null() {
        return xr::Result::ERROR_VALIDATION_FAILURE;
    }
    if let Err(error) = system::get(instance, system_id) {
        return error;
    }

    let requirements = unsafe { &mut *requirements };
    if requirements.ty != xr::GraphicsRequirementsOpenGLKHR::TYPE {
        log::error!(
            "xrGetOpenGLGraphicsRequirementsKHR: unexpected type in \
             XrGraphicsRequirementsOpenGLKHR"
        );
        return xr::Result::ERROR_VALIDATION_FAILURE;
    }

    // 4.1 is the newest version macOS offers, and it is more than this runtime asks for.
    requirements.min_api_version_supported = xr::Version::new(4, 1, 0);
    requirements.max_api_version_supported = xr::Version::new(4, 6, 0);
    xr::Result::SUCCESS
}
```

Every structure in a chain starts with `type` and `next`, which is what makes a chain walkable by a runtime that does not know the structures in it. The specification also says a runtime must ignore structures it does not recognize, including those from an extension the application did not enable, which is why the loop can skip anything it does not want.

Each binding also carries handles to the application's OpenGL context: `hDC` and `hGLRC` on Windows, the display, drawable and context on X11. We don't need to read them right now. An OpenGL call acts on whichever context is current on the thread making it, and this runtime only calls OpenGL from inside the application's calls, on the application's rendering thread, where its context is already current. A runtime that reads textures on a thread of its own would need the handles, so it could make the context current there.

Now store the answer. In `src/session.rs`, add the field to `Session`:

```rust
    /// The API the application renders with, read from the binding it passed in.
    pub graphics: Graphics,
```

and read the binding in `xrCreateSession`, in place of the comment that said the binding was not read yet:

```rust
    // `next` carries the graphics binding, which says which graphics API the application will
    // render with. Every image the runtime hands out afterwards is in that API's terms, so this
    // is decided once, here, and kept on the session.
    let graphics = graphics::detect(create_info.next);
```

with the field set next to the others:

```rust
        graphics,
```

The imports at the top of the file grow with the new module:

```rust
use crate::graphics::{self, Graphics};
```

## The OpenGL calls

Add OpenGL calls to `src/graphics.rs`. These create a texture, fill it, read it, delete it, and see whether the driver complained.

```rust
/// The target for every texture a swapchain holds.
const GL_TEXTURE_2D: u32 = 0x0DE1;
/// sRGB, eight bits per channel, with alpha. The one format we hand out and accept back.
pub const GL_SRGB8_ALPHA8: i32 = 0x8C43;
/// The pixel format for uploads and read backs.
const GL_RGBA: u32 = 0x1908;
/// The pixel type for uploads and read backs.
const GL_UNSIGNED_BYTE: u32 = 0x1401;
const GL_TEXTURE_MIN_FILTER: u32 = 0x2801;
const GL_TEXTURE_MAG_FILTER: u32 = 0x2800;
const GL_LINEAR: i32 = 0x2601;
const GL_NO_ERROR: u32 = 0;

#[cfg_attr(target_os = "windows", link(name = "opengl32"))]
#[cfg_attr(target_os = "macos", link(name = "OpenGL", kind = "framework"))]
#[cfg_attr(all(unix, not(target_os = "macos")), link(name = "GL"))]
unsafe extern "system" {
    fn glGenTextures(count: i32, textures: *mut u32);
    fn glDeleteTextures(count: i32, textures: *const u32);
    fn glBindTexture(target: u32, texture: u32);
    fn glTexParameteri(target: u32, name: u32, value: i32);
    fn glTexImage2D(
        target: u32,
        level: i32,
        internal_format: i32,
        width: i32,
        height: i32,
        border: i32,
        format: u32,
        pixel_type: u32,
        pixels: *const c_void,
    );
    fn glGetTexImage(target: u32, level: i32, format: u32, pixel_type: u32, pixels: *mut c_void);
    fn glGetError() -> u32;
}

/// Creates an empty texture with the format a swapchain image uses.
pub fn create_texture(width: u32, height: u32) -> u32 {
    let mut texture = 0;
    unsafe {
        glGenTextures(1, &mut texture);
        glBindTexture(GL_TEXTURE_2D, texture);
        // Sampling is never minified in a swapchain, but a texture without filters is not
        // complete, and an incomplete texture is an error to draw from.
        glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MIN_FILTER, GL_LINEAR);
        glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MAG_FILTER, GL_LINEAR);
        glTexImage2D(
            GL_TEXTURE_2D,
            0,
            GL_SRGB8_ALPHA8,
            width as i32,
            height as i32,
            0,
            GL_RGBA,
            GL_UNSIGNED_BYTE,
            std::ptr::null(),
        );
    }
    check("creating a texture");
    texture
}

pub fn delete_texture(texture: u32) {
    unsafe { glDeleteTextures(1, &texture) };
}

/// Copies a texture's pixels into `pixels`, which must hold `width * height * 4` bytes.
pub fn read_texture(texture: u32, width: u32, height: u32, pixels: &mut [u8]) {
    unsafe {
        glBindTexture(GL_TEXTURE_2D, texture);
        glGetTexImage(
            GL_TEXTURE_2D,
            0,
            GL_RGBA,
            GL_UNSIGNED_BYTE,
            pixels.as_mut_ptr().cast(),
        );
    }
    check("reading a texture");

    // OpenGL puts the first row of an image at the bottom, because the specification says the
    // bottom left corner of a swapchain image is its origin. The flip happens here so that the
    // first row in memory is the top of the picture, the way files and Vulkan, Metal and D3D
    // store it.
    let row = (width as usize) * 4;
    for top in 0..(height as usize) / 2 {
        let bottom = (height as usize) - 1 - top;
        let (first, second) = pixels.split_at_mut(bottom * row);
        first[(top * row)..(top * row + row)].swap_with_slice(&mut second[..row]);
    }
}

/// Logs the OpenGL errors the driver is holding, oldest first.
fn check(what: &str) {
    loop {
        let error = unsafe { glGetError() };
        if error == GL_NO_ERROR {
            return;
        }
        log::error!("OpenGL error {error:#x} while {what}");
    }
}
```

The `link` attribute is why this is a build-time dependency and not a runtime one: on Windows the crate links `opengl32.lib`, on macOS the `OpenGL` framework, and on Linux `libGL`, which is why a Linux build needs the GL development package installed. The alternative is to load the library and its function pointers at runtime, which is what a runtime that wants to build without a GL SDK would do, and it is thirty lines of `libloading` for no gain here.

The row reversal is about the graphics API more than about files. The swapchain image has its origin at the bottom left, so `glGetTexImage` returns the rows bottom first. The runtime keeps pixels in memory with the top row first, the way files do and the way Vulkan, Metal and D3D do. The flip happens in `read_texture`, because that is the one function that knows which API produced the pixels. A compositor drawing in OpenGL would not flip at all, since the application's texture and the window are both bottom left. Without the flip, every file would be upside down.

Nothing in the runtime creates or reads a texture yet, so the build warns that the functions have no caller. That goes away in the next two chapters.

## Dispatch

One name in `instance_function`, next to `xrRequestExitSession`, in `src/lib.rs`:

```rust
        "xrGetOpenGLGraphicsRequirementsKHR" => graphics::get_open_gl_graphics_requirements,
```

and the new module in `src/lib.rs`, which keeps the list alphabetical:

```rust
mod events;
mod graphics;
mod instance;
mod session;
mod system;
mod utils;
```

## Build and test

The test application now needs an OpenGL context:

```bash
pip install glfw PyOpenGL
```

Replace `test.py`:

```python
import sys

import glfw
import xr
from OpenGL import GL


def graphics_binding():
    """The structure that says which API the application renders with."""
    if sys.platform == "win32":
        return xr.GraphicsBindingOpenGLWin32KHR()
    if sys.platform == "darwin":
        # OpenXR has no OpenGL binding structure for macOS. The runtime assumes OpenGL when the
        # chain is empty.
        return None
    return xr.GraphicsBindingOpenGLXlibKHR()


# A hidden window is enough: the application needs a context, not something on screen.
glfw.init()
glfw.window_hint(glfw.VISIBLE, glfw.FALSE)
glfw.window_hint(glfw.CONTEXT_VERSION_MAJOR, 3)
glfw.window_hint(glfw.CONTEXT_VERSION_MINOR, 3)
glfw.window_hint(glfw.OPENGL_PROFILE, glfw.OPENGL_CORE_PROFILE)
glfw.window_hint(glfw.OPENGL_FORWARD_COMPAT, glfw.TRUE)
window = glfw.create_window(64, 64, "demo", None, None)
glfw.make_context_current(window)
print("OpenGL:", GL.glGetString(GL.GL_VERSION).decode())

instance = xr.create_instance(
    xr.InstanceCreateInfo(enabled_extension_names=["XR_KHR_opengl_enable"])
)
system_id = xr.get_system(
    instance, xr.SystemGetInfo(form_factor=xr.FormFactor.HEAD_MOUNTED_DISPLAY)
)


def version(value: int) -> str:
    """Formats an XrVersion, which packs major, minor and patch into one number."""
    return f"{value >> 48}.{(value >> 32) & 0xFFFF}.{value & 0xFFFFFFFF}"


requirements = xr.get_opengl_graphics_requirements_khr(instance, system_id)
print(
    "OpenGL versions:",
    version(requirements.min_api_version_supported),
    "to",
    version(requirements.max_api_version_supported),
)

session = xr.create_session(
    instance, xr.SessionCreateInfo(system_id=system_id, next=graphics_binding())
)


def next_state() -> xr.SessionState:
    """Polls until the session reports a state change, and returns the new state."""
    while True:
        try:
            event = xr.poll_event(instance)
        except xr.EventUnavailable:
            raise RuntimeError("the runtime has nothing more to report")
        if event.type != xr.StructureType.EVENT_DATA_SESSION_STATE_CHANGED:
            print("ignoring event type", event.type)
            continue
        changed = xr.EventDataSessionStateChanged.from_buffer(event)
        state = xr.SessionState(changed.state)
        print(f"state: {state.name} at {changed.time}ns")
        return state


assert next_state() == xr.SessionState.IDLE
assert next_state() == xr.SessionState.READY

xr.begin_session(
    session,
    xr.SessionBeginInfo(
        primary_view_configuration_type=xr.ViewConfigurationType.PRIMARY_STEREO
    ),
)
assert next_state() == xr.SessionState.SYNCHRONIZED
assert next_state() == xr.SessionState.VISIBLE
assert next_state() == xr.SessionState.FOCUSED

for frame in range(5):
    state = xr.wait_frame(session, xr.FrameWaitInfo())
    xr.begin_frame(session, xr.FrameBeginInfo())
    print(f"frame {frame}: display time {state.predicted_display_time}")
    xr.end_frame(
        session,
        xr.FrameEndInfo(
            display_time=state.predicted_display_time,
            environment_blend_mode=xr.EnvironmentBlendMode.OPAQUE,
            layer_count=0,
            layers=None,
        ),
    )

xr.request_exit_session(session)
assert next_state() == xr.SessionState.STOPPING

xr.end_session(session)
assert next_state() == xr.SessionState.IDLE
assert next_state() == xr.SessionState.EXITING

xr.destroy_session(session)
xr.destroy_instance(instance)
glfw.terminate()
print("ok")
```

Build and run:

```bash
cargo build
python test.py
```

You should see:

```
OpenGL: 3.3.0 NVIDIA 592.00
OpenGL versions: 4.1.0 to 4.6.0
state: IDLE at 1000000000ns
state: READY at 1000008900ns
state: SYNCHRONIZED at 1000115200ns
state: VISIBLE at 1000116000ns
state: FOCUSED at 1000116600ns
frame 0: display time 1011111101
frame 1: display time 1022222212
frame 2: display time 1033333323
frame 3: display time 1044444434
frame 4: display time 1055555545
state: STOPPING at 1064863000ns
state: IDLE at 1064972300ns
state: EXITING at 1064973100ns
ok
```

The OpenGL version line says whatever your driver reports. The two version numbers after it are the ones the runtime wrote into the requirements structure, which the application asked for before it created the session.

Nothing is drawn yet. The session now carries the graphics API, and the application has a context to draw with, but the runtime gives it nothing to draw into.

## Rules that will matter later

- **The binding is chosen once.** Everything the runtime allocates afterwards is in that API's terms, which is why the binding arrives at `xrCreateSession` and nowhere else.
- **The context handles are only needed off the render thread.** A runtime that reads textures on the thread the application calls from has the right context current already.
- **The origin is per API.** OpenGL puts the bottom of the picture at row zero, Vulkan, Metal and D3D put the top there. Convert at the boundary, once.

## What is still missing

The runtime knows which API the session renders with, and it can create, read and delete OpenGL textures. It cannot yet give the application an image to draw into. The next chapter adds swapchains: the images themselves, and the acquire, wait and release cycle around them.
