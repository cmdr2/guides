# 10. Swapchains

[Chapter 9](09-graphics.md) taught the runtime which graphics API a session uses, and gave it the OpenGL calls it needs to make textures. The application still has nowhere to draw. This chapter adds swapchains: the images the runtime creates and the application fills, and the three calls that lend an image out and take it back.

Most of the work here is validation and state. The interesting part is what a swapchain is and how its images move between the application and the runtime, so that comes first.

## What a swapchain is

A swapchain is a set of images the runtime creates for the application to draw into. The images are in the session's graphics API: OpenGL textures for this runtime, `VkImage` objects for a Vulkan runtime. All the images in one swapchain have the same size and the same format.

An application never draws to the display itself. It draws into a swapchain image, releases it, and then names the swapchain in the frame it submits. The runtime decides what reaches the display: on a headset it puts the two eyes together, adds anything else the application submitted, and reprojects the result to the latest head pose. The image the application drew is the input to all of that.

The runtime owns the images and the application borrows them. A swapchain's job is to keep that borrowing orderly: it hands out the next image in turn, holds an image back while the runtime is still reading it, and remembers which image was released last. That cycle is described in "The life of an image" below.

A stereo application usually creates one swapchain per eye, each at the size that eye's view recommends from [chapter 7](07-view-configurations.md). One swapchain shared by both eyes works too, see "Sub-images" below.

## The number of images

The specification leaves the number of images in a swapchain to the runtime. Most runtimes pick three, and the reason is the compositor. It can hold the last two frames the application submitted: the newest one goes to the display, and the one before it is what the compositor compares against to see how the picture moved. That comparison is what reprojection uses to show a frame the application has not delivered yet. The third image is the one the application draws into while those two are held. With two, it would have to wait for the compositor to let go of one first.

More images do not add latency. A swapchain is not a queue. `xrEndFrame` takes the image the application released last, so an older released image is simply never shown. The extra image is room to work, so the application can render while the compositor is still reading another one.

## Sub-images

A frame does not point at a swapchain image directly. It points at an `XrSwapchainSubImage`, which says which part of which image to use. The structure has three fields:

- `swapchain` is the swapchain handle.
- `imageRect` is the piece of the image that is in use, in pixels: an offset and an extent. An application that renders into a 1000 by 1000 region of a larger image says so here. Where the rectangle's origin sits depends on the graphics API, bottom left for OpenGL and top left for Vulkan.
- `imageArrayIndex` picks one slice out of an array texture. It is 0 unless the swapchain was created with `arraySize` above 1, and the runtime has to reject an index that is too large.

The split between a swapchain and a sub-image is there so that one image can supply more than one part of a frame. Two layouts are common:

- One swapchain per eye, each view using the whole of its own image. That is what the test application in this chapter does.
- One wide swapchain shared by both eyes. The left view's rectangle is the left half of the image and the right view's rectangle is the right half. The application renders both eyes into one image, and one swapchain covers the frame.

A sub-image arrives with composition layers, which this runtime does not have yet. Each layer view carries an `XrSwapchainSubImage` saying where that view's pixels are. Until layers arrive the runtime reads a whole image at a time, and the layer chapter is where the rectangle gets checked.

## The life of an image

An image in a swapchain is either with the application or with the runtime. The application moves it back and forth with three calls:

| Call | What it means | What this runtime does |
| ---- | ------------- | ---------------------- |
| `xrAcquireSwapchainImage` | The application claims the next image in the rotation. It gets back the index of that image. | Picks the next image. Fails with `XR_ERROR_CALL_ORDER_INVALID` if that image is still held. |
| `xrWaitSwapchainImage` | The application asks to be allowed to write. The call blocks until the runtime is done reading the image, or the timeout runs out. | Returns at once. Nothing else reads the textures. |
| `xrReleaseSwapchainImage` | The application is done with the image and hands it back. | Remembers the image as the last released and lets the runtime read it. |

The order is always acquire, then wait, then release, and each call can be made once per image. Acquire comes first so that the application knows which image it is dealing with. Wait comes separately because acquire is not a promise that the image is free: in a runtime with a compositor, the image may still be sampled by the compositor's graphics work for the previous frame. Wait is the one call that can block. The timeout is in `XrSwapchainImageWaitInfo`; if it expires the call returns `XR_TIMEOUT_EXPIRED` and the application can skip the frame, and `XR_INFINITE_DURATION` waits until the image is free.

Release does not mean the runtime is finished with the image. It means the runtime may now read it. The image stays with the runtime until the application acquires it again, which is why a release is not the end of anything. When a frame names a swapchain in a layer, the compositor uses the most recently released image of that swapchain. An image that is released and then never named in a layer is never shown.

Applications do not have to finish one image before starting the next. A renderer that pipelines two frames acquires and waits on one image while an older one is still being read, and the queues behind acquire and release are what make that work. The images come out in rotation, and wait and release work on the oldest image first.

The static image flag changes the cycle. A swapchain created with `XR_SWAPCHAIN_CREATE_STATIC_IMAGE_BIT` has exactly one image, the application acquires and releases it once, and the runtime keeps the picture for good. The application never acquires it again. That is the right shape for a background or a logo that never changes.

## Swapchain formats

Before an application can create a swapchain it has to ask which pixel formats the runtime supports. Add `src/swapchain.rs` with its imports:

```rust
use std::collections::VecDeque;
use std::sync::{Arc, LazyLock, Mutex};

use openxr_sys as xr;
use xr::Handle;

use crate::graphics::{self, Graphics};
use crate::session;
use crate::system;
use crate::utils::Registry;
```

and the first function below them:

```rust
pub unsafe extern "system" fn enumerate_swapchain_formats(
    session: xr::Session,
    capacity: u32,
    count: *mut u32,
    formats: *mut i64,
) -> xr::Result {
    if count.is_null() {
        return xr::Result::ERROR_VALIDATION_FAILURE;
    }
    if session::get(session).is_none() {
        return xr::Result::ERROR_HANDLE_INVALID;
    }

    // One format: sRGB, eight bits per channel, with alpha. Sorted by preference, which for a list
    // of one means nothing.
    unsafe { *count = 1 };

    if capacity == 0 {
        return xr::Result::SUCCESS;
    }
    if formats.is_null() {
        return xr::Result::ERROR_VALIDATION_FAILURE;
    }
    if capacity < 1 {
        return xr::Result::ERROR_SIZE_INSUFFICIENT;
    }

    unsafe { *formats = graphics::GL_SRGB8_ALPHA8 as i64 };
    xr::Result::SUCCESS
}
```

The two-call idiom again, this time with an array of `int64_t`. The format is the graphics API's own format number, not an OpenXR enum: for OpenGL it is the internal format passed to `glTexImage2D`, which is why `GL_SRGB8_ALPHA8` appears as the number `0x8C43`.

sRGB is the right choice for a compositor. The application writes colours that are already in sRGB space, the texture stores them without a conversion, and the eventual display expects them in that space too. A linear format would mean an application that does not apply the conversion itself produces an image that looks washed out.

## The swapchain object

The object, its per-image state, and the textures themselves:

```rust
/// How many images a swapchain holds.
///
/// The specification leaves the number to the runtime. Three is the usual answer: the compositor
/// reads the newest image for the display and keeps the one before it to compare against, and the
/// application draws into the third.
const IMAGE_COUNT: usize = 3;

/// Everything the runtime remembers about one swapchain.
#[derive(Debug)]
pub struct Swapchain {
    pub session: xr::Session,
    pub width: u32,
    pub height: u32,
    /// A static swapchain hands out its only image once, for the whole life of the session.
    static_image: bool,
    /// The textures behind the images, created when the swapchain was.
    textures: Vec<u32>,
    state: Mutex<State>,
}

/// Where each image is in its cycle.
///
/// An image moves from idle to acquired to waited to idle, and the two queues remember the order
/// of the moves. `xrWaitSwapchainImage` waits on the oldest image that was acquired, and
/// `xrReleaseSwapchainImage` releases the oldest that was waited on.
#[derive(Debug)]
struct State {
    acquired: VecDeque<usize>,
    waited: VecDeque<usize>,
    /// The image the next acquire hands out, so the application rotates through all of them.
    next: usize,
    /// The last image released, which is the one the submitted frame shows.
    released: Option<usize>,
}

impl Swapchain {
    fn new(
        session: xr::Session,
        graphics: Graphics,
        width: u32,
        height: u32,
        image_count: usize,
        static_image: bool,
    ) -> Self {
        Self {
            session,
            width,
            height,
            static_image,
            textures: create_textures(graphics, width, height, image_count),
            state: Mutex::new(State {
                acquired: VecDeque::new(),
                waited: VecDeque::new(),
                next: 0,
                released: None,
            }),
        }
    }
}

static SWAPCHAINS: LazyLock<Registry<Swapchain>> = LazyLock::new(Registry::new);

/// Creates the images of a swapchain in the application's graphics API.
///
/// This is the one place that has to know which API the session renders with, and the only one
/// that would grow a second arm for a second API. An OpenGL texture is created in whatever
/// context is current, which is the application's.
fn create_textures(graphics: Graphics, width: u32, height: u32, count: usize) -> Vec<u32> {
    match graphics {
        Graphics::OpenGl => (0..count)
            .map(|_| graphics::create_texture(width, height))
            .collect(),
    }
}

pub fn get(swapchain: xr::Swapchain) -> Option<Arc<Swapchain>> {
    SWAPCHAINS.get(swapchain.into_raw())
}
```

The swapchain is created once with all of its images, and the textures are never replaced. That is why the texture handles, and the image count, can be handed to the application on every `xrEnumerateSwapchainImages` call without asking the graphics driver again.

## Creating a swapchain

Creating one is mostly validation. A swapchain that does not match what the session and the system can do is a bug in the application, and every check here has a specific error code.

```rust
pub unsafe extern "system" fn create_swapchain(
    session: xr::Session,
    create_info: *const xr::SwapchainCreateInfo,
    swapchain: *mut xr::Swapchain,
) -> xr::Result {
    if create_info.is_null() || swapchain.is_null() {
        return xr::Result::ERROR_VALIDATION_FAILURE;
    }
    unsafe { *swapchain = xr::Swapchain::NULL };

    let Some(session_obj) = session::get(session) else {
        return xr::Result::ERROR_HANDLE_INVALID;
    };

    let create_info = unsafe { &*create_info };
    if create_info.ty != xr::SwapchainCreateInfo::TYPE {
        log::error!("xrCreateSwapchain: unexpected type in XrSwapchainCreateInfo");
        return xr::Result::ERROR_VALIDATION_FAILURE;
    }

    // The only format we hand out, and the only one we take back.
    if create_info.format != graphics::GL_SRGB8_ALPHA8 as i64 {
        log::error!(
            "xrCreateSwapchain: format {} is not supported",
            create_info.format
        );
        return xr::Result::ERROR_SWAPCHAIN_FORMAT_UNSUPPORTED;
    }
    // Multisampling, cube faces, texture arrays and mipmaps are all things a projection layer does
    // not need, and none of them are implemented.
    if create_info.sample_count != 1
        || create_info.face_count != 1
        || create_info.array_size != 1
        || create_info.mip_count != 1
    {
        log::error!(
            "xrCreateSwapchain: {} samples, {} faces, {} layers, {} mips are not supported",
            create_info.sample_count,
            create_info.face_count,
            create_info.array_size,
            create_info.mip_count
        );
        return xr::Result::ERROR_FEATURE_UNSUPPORTED;
    }
    if create_info.width == 0 || create_info.height == 0 {
        log::error!("xrCreateSwapchain: the image size must not be zero");
        return xr::Result::ERROR_VALIDATION_FAILURE;
    }

    // A swapchain may be larger than the recommendation, never larger than the maximum.
    let Ok(system) = system::get(session_obj.instance, session_obj.system_id) else {
        return xr::Result::ERROR_SYSTEM_INVALID;
    };
    let Some((max_width, max_height)) = system.max_image_rect() else {
        return xr::Result::ERROR_SYSTEM_INVALID;
    };
    if create_info.width > max_width || create_info.height > max_height {
        log::error!(
            "xrCreateSwapchain: {}x{} is larger than the maximum of {max_width}x{max_height}",
            create_info.width,
            create_info.height
        );
        return xr::Result::ERROR_VALIDATION_FAILURE;
    }

    // Every flag except the static one is unsupported. A static swapchain is one image, because
    // the application only ever renders into it once.
    let flags = create_info.create_flags.into_raw();
    let static_image = flags & xr::SwapchainCreateFlags::STATIC_IMAGE.into_raw() != 0;
    if flags & !xr::SwapchainCreateFlags::STATIC_IMAGE.into_raw() != 0 {
        log::error!("xrCreateSwapchain: create flags {flags:#x} are not supported");
        return xr::Result::ERROR_FEATURE_UNSUPPORTED;
    }

    // The usage flags are not read. The OpenGL extension says a runtime must ignore them, because
    // an OpenGL texture has no usage bits to map them to (section 12.19.6 of the specification).

    let image_count = if static_image { 1 } else { IMAGE_COUNT };
    let handle = SWAPCHAINS.insert(Swapchain::new(
        session,
        session_obj.graphics,
        create_info.width,
        create_info.height,
        image_count,
        static_image,
    ));
    unsafe { *swapchain = xr::Swapchain::from_raw(handle) };

    log::debug!(
        "xrCreateSwapchain: {handle:#x} {}x{}, {image_count} images",
        create_info.width,
        create_info.height
    );
    xr::Result::SUCCESS
}
```

`max_image_rect` is a new helper on `System`, in `src/system.rs`, next to `view_configuration`:

```rust
    /// The largest image any of this system's views accepts.
    pub fn max_image_rect(&self) -> Option<(u32, u32)> {
        self.view_configurations
            .iter()
            .flat_map(|configuration| &configuration.views)
            .map(|view| (view.max_image_rect_width, view.max_image_rect_height))
            .max()
    }
```

The size check uses the maximum from [chapter 7](07-view-configurations.md), not the recommendation. An application is allowed to render at any size up to the maximum, and a runtime that only accepted the recommendation would break the applications that render smaller to save fill rate, which is most of them.

!!! Note

    The usage flags are the one field of `XrSwapchainCreateInfo` that the runtime ignores, and it is right to. The OpenGL extension says valid usage flags "should be ignored as there is no mapping to OpenGL texture settings". In Vulkan they would decide how the image is created, and a mismatch would show up as an application that cannot bind the image it asked for.

## Enumerating the images

The application asks for the images with another two-call idiom, and this time the array is typed: `XrSwapchainImageOpenGLKHR`, whose last field is the texture name.

```rust
pub unsafe extern "system" fn enumerate_swapchain_images(
    swapchain: xr::Swapchain,
    capacity: u32,
    count: *mut u32,
    images: *mut xr::SwapchainImageBaseHeader,
) -> xr::Result {
    if count.is_null() {
        return xr::Result::ERROR_VALIDATION_FAILURE;
    }
    let Some(swapchain_obj) = get(swapchain) else {
        return xr::Result::ERROR_HANDLE_INVALID;
    };

    let total = swapchain_obj.textures.len();
    unsafe { *count = total as u32 };

    if capacity == 0 {
        return xr::Result::SUCCESS;
    }
    if images.is_null() {
        return xr::Result::ERROR_VALIDATION_FAILURE;
    }
    if (capacity as usize) < total {
        return xr::Result::ERROR_SIZE_INSUFFICIENT;
    }

    // The array is of one graphics API's image structure, but the parameter is a pointer to the
    // base structure, which is smaller. Stepping in the base type would land between entries, so
    // the cast happens first and the offset is in the type that is actually written.
    let entries = images.cast::<xr::SwapchainImageOpenGLKHR>();
    for (index, texture) in swapchain_obj.textures.iter().enumerate() {
        let entry = unsafe { &mut *entries.add(index) };
        // The application says what type it expects, and the runtime has to agree before it
        // writes the rest. `next` is the application's chain and is left alone.
        if entry.ty != xr::SwapchainImageOpenGLKHR::TYPE {
            log::error!("xrEnumerateSwapchainImages: unexpected type in the image array");
            return xr::Result::ERROR_VALIDATION_FAILURE;
        }
        entry.image = *texture;
    }
    xr::Result::SUCCESS
}
```

The cast and the comment above it are worth a second look, because the same mistake is easy to make in C. `XrSwapchainImageBaseHeader` is a `type` and a `next`: sixteen bytes. `XrSwapchainImageOpenGLKHR` is those two fields plus the texture name: twenty-four. Adding to the pointer before the cast moves in sixteen-byte steps and writes every other entry into the middle of the one before it. Adding after the cast moves in twenty-four, which is what the application's array uses.

The specification also requires the runtime to check the type of each entry before writing it. That is an odd rule at first: the runtime is writing the structure, so why would it read it? Because the application allocated the array and set the types, and a pointer to the wrong type would otherwise be filled with the wrong layout.

The images must be the same on every call for the lifetime of the swapchain. They are: the textures are created once, when the swapchain is.

## Acquire, wait, release

The three functions from "The life of an image" are one state machine per swapchain.

```rust
pub unsafe extern "system" fn acquire_swapchain_image(
    swapchain: xr::Swapchain,
    acquire_info: *const xr::SwapchainImageAcquireInfo,
    index: *mut u32,
) -> xr::Result {
    if index.is_null() {
        return xr::Result::ERROR_VALIDATION_FAILURE;
    }
    if !acquire_info.is_null() {
        let acquire_info = unsafe { &*acquire_info };
        if acquire_info.ty != xr::SwapchainImageAcquireInfo::TYPE {
            log::error!("xrAcquireSwapchainImage: unexpected type in XrSwapchainImageAcquireInfo");
            return xr::Result::ERROR_VALIDATION_FAILURE;
        }
    }
    let Some(swapchain_obj) = get(swapchain) else {
        return xr::Result::ERROR_HANDLE_INVALID;
    };

    let mut state = swapchain_obj.state.lock().unwrap();
    // A static swapchain has one image and one use, for the whole life of the session.
    if swapchain_obj.static_image && state.released.is_some() {
        log::error!("xrAcquireSwapchainImage: a static swapchain is acquired only once");
        return xr::Result::ERROR_CALL_ORDER_INVALID;
    }
    // The next image in the rotation, unless the application still holds it. A real runtime would
    // block here until the compositor was done with the oldest image; this one reads the images at
    // the end of the frame, so an image that is not idle is an application that acquired more
    // images than it released.
    let next = state.next;
    if state.acquired.contains(&next) || state.waited.contains(&next) {
        log::error!("xrAcquireSwapchainImage: image {next} is still in use");
        return xr::Result::ERROR_CALL_ORDER_INVALID;
    }

    state.acquired.push_back(next);
    state.next = (next + 1) % swapchain_obj.textures.len();
    unsafe { *index = next as u32 };
    xr::Result::SUCCESS
}

pub unsafe extern "system" fn wait_swapchain_image(
    swapchain: xr::Swapchain,
    wait_info: *const xr::SwapchainImageWaitInfo,
) -> xr::Result {
    if wait_info.is_null() {
        return xr::Result::ERROR_VALIDATION_FAILURE;
    }
    let wait_info = unsafe { &*wait_info };
    if wait_info.ty != xr::SwapchainImageWaitInfo::TYPE {
        log::error!("xrWaitSwapchainImage: unexpected type in XrSwapchainImageWaitInfo");
        return xr::Result::ERROR_VALIDATION_FAILURE;
    }
    let Some(swapchain_obj) = get(swapchain) else {
        return xr::Result::ERROR_HANDLE_INVALID;
    };

    let mut state = swapchain_obj.state.lock().unwrap();
    let Some(index) = state.acquired.pop_front() else {
        return xr::Result::ERROR_CALL_ORDER_INVALID;
    };
    // Nothing is reading these textures behind the application's back, so the wait is over before
    // it starts and the timeout is never used.
    state.waited.push_back(index);
    xr::Result::SUCCESS
}

pub unsafe extern "system" fn release_swapchain_image(
    swapchain: xr::Swapchain,
    release_info: *const xr::SwapchainImageReleaseInfo,
) -> xr::Result {
    if !release_info.is_null() {
        let release_info = unsafe { &*release_info };
        if release_info.ty != xr::SwapchainImageReleaseInfo::TYPE {
            log::error!("xrReleaseSwapchainImage: unexpected type in XrSwapchainImageReleaseInfo");
            return xr::Result::ERROR_VALIDATION_FAILURE;
        }
    }
    let Some(swapchain_obj) = get(swapchain) else {
        return xr::Result::ERROR_HANDLE_INVALID;
    };

    let mut state = swapchain_obj.state.lock().unwrap();
    if swapchain_obj.static_image && state.released.is_some() {
        log::error!("xrReleaseSwapchainImage: a static swapchain is released only once");
        return xr::Result::ERROR_CALL_ORDER_INVALID;
    }
    let Some(index) = state.waited.pop_front() else {
        return xr::Result::ERROR_CALL_ORDER_INVALID;
    };
    state.released = Some(index);
    xr::Result::SUCCESS
}
```

Acquire hands out the next image in the rotation and does not wait for it, which is exactly what the specification says: it "only provides the index of the swapchain image, for example for use in recording command buffers". The waiting is `xrWaitSwapchainImage`'s job, and for us it is a no-op, because nothing else ever touches these textures. A runtime with a compositor of its own would make this function wait until the compositor had finished reading the oldest image, which is what keeps the application from overwriting a frame that is still on its way to the display.

The timeout is ignored. The specification allows that as long as the wait cannot block forever, and this one cannot block at all.

!!! Note

    An application may hold more than one image at a time, and a renderer that pipelines two frames does. The rotation and the two queues are what make that work: acquire walks forward, wait takes the oldest acquired image, release takes the oldest waited one. The only order that fails is acquiring an image that is still held, which is the `XR_ERROR_CALL_ORDER_INVALID` above.

## Destroying a swapchain

```rust
pub unsafe extern "system" fn destroy_swapchain(swapchain: xr::Swapchain) -> xr::Result {
    let Some(destroyed) = SWAPCHAINS.remove(swapchain.into_raw()) else {
        return xr::Result::ERROR_HANDLE_INVALID;
    };
    for texture in &destroyed.textures {
        graphics::delete_texture(*texture);
    }
    log::debug!("xrDestroySwapchain: {swapchain:?}");
    xr::Result::SUCCESS
}
```

and the cascade, because `xrDestroySession` destroys its swapchains:

```rust
/// Removes every swapchain that belongs to `session` and frees its textures.
pub fn destroy_all(session: xr::Session) {
    for swapchain in SWAPCHAINS.remove_all(|swapchain| swapchain.session == session) {
        for texture in &swapchain.textures {
            graphics::delete_texture(*texture);
        }
    }
}
```

The call goes at the top of `xrDestroySession` in `src/session.rs`, above the registry lookup, the same way the instance destroys its sessions in [chapter 6](06-session.md):

```rust
    // Swapchains belong to the session, so they go with it.
    swapchain::destroy_all(session);
```

with `swapchain` added to the imports at the top of the file:

```rust
use crate::swapchain;
```

`remove_all` is a new method on `Registry` in `src/utils.rs`, next to `remove_if`. The difference matters: the cascade has to free the textures, which means holding the objects while they are removed, not just dropping them.

```rust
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
```

## Dispatch

Seven names in `instance_function`, next to `xrRequestExitSession`, in `src/lib.rs`:

```rust
        "xrEnumerateSwapchainFormats" => swapchain::enumerate_swapchain_formats,
        "xrCreateSwapchain" => swapchain::create_swapchain,
        "xrDestroySwapchain" => swapchain::destroy_swapchain,
        "xrEnumerateSwapchainImages" => swapchain::enumerate_swapchain_images,
        "xrAcquireSwapchainImage" => swapchain::acquire_swapchain_image,
        "xrWaitSwapchainImage" => swapchain::wait_swapchain_image,
        "xrReleaseSwapchainImage" => swapchain::release_swapchain_image,
```

and `mod swapchain;` in the module list in `src/lib.rs`, which keeps the list alphabetical:

```rust
mod events;
mod graphics;
mod instance;
mod session;
mod swapchain;
mod system;
mod utils;
```

## Build and test

The test application now draws a triangle into the images the runtime makes. Replace `test.py`:

```python
import ctypes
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


# A hidden window is enough: everything is drawn into the runtime's textures, not into the window.
glfw.init()
glfw.window_hint(glfw.VISIBLE, glfw.FALSE)
glfw.window_hint(glfw.CONTEXT_VERSION_MAJOR, 3)
glfw.window_hint(glfw.CONTEXT_VERSION_MINOR, 3)
glfw.window_hint(glfw.OPENGL_PROFILE, glfw.OPENGL_CORE_PROFILE)
glfw.window_hint(glfw.OPENGL_FORWARD_COMPAT, glfw.TRUE)
window = glfw.create_window(64, 64, "demo", None, None)
glfw.make_context_current(window)
print("OpenGL:", GL.glGetString(GL.GL_VERSION).decode())

VERTEX = """#version 330 core
layout(location = 0) in vec2 position;
uniform float angle;
void main() {
    float c = cos(angle);
    float s = sin(angle);
    gl_Position = vec4(mat2(c, s, -s, c) * position, 0.0, 1.0);
}
"""

FRAGMENT = """#version 330 core
out vec4 colour;
uniform vec3 tint;
void main() {
    colour = vec4(tint, 1.0);
}
"""


def build_program():
    def compile_shader(kind, source):
        shader = GL.glCreateShader(kind)
        GL.glShaderSource(shader, source)
        GL.glCompileShader(shader)
        assert GL.glGetShaderiv(shader, GL.GL_COMPILE_STATUS), GL.glGetShaderInfoLog(shader)
        return shader

    program = GL.glCreateProgram()
    GL.glAttachShader(program, compile_shader(GL.GL_VERTEX_SHADER, VERTEX))
    GL.glAttachShader(program, compile_shader(GL.GL_FRAGMENT_SHADER, FRAGMENT))
    GL.glLinkProgram(program)
    assert GL.glGetProgramiv(program, GL.GL_LINK_STATUS), GL.glGetProgramInfoLog(program)
    return program


program = build_program()
angle_location = GL.glGetUniformLocation(program, "angle")
tint_location = GL.glGetUniformLocation(program, "tint")

vao = GL.glGenVertexArrays(1)
GL.glBindVertexArray(vao)
buffer = GL.glGenBuffers(1)
GL.glBindBuffer(GL.GL_ARRAY_BUFFER, buffer)
triangle = (ctypes.c_float * 6)(-0.6, -0.5, 0.6, -0.5, 0.0, 0.6)
GL.glBufferData(GL.GL_ARRAY_BUFFER, ctypes.sizeof(triangle), triangle, GL.GL_STATIC_DRAW)
GL.glVertexAttribPointer(0, 2, GL.GL_FLOAT, GL.GL_FALSE, 0, None)
GL.glEnableVertexAttribArray(0)
GL.glBindVertexArray(0)

instance = xr.create_instance(
    xr.InstanceCreateInfo(enabled_extension_names=["XR_KHR_opengl_enable"])
)
system_id = xr.get_system(
    instance, xr.SystemGetInfo(form_factor=xr.FormFactor.HEAD_MOUNTED_DISPLAY)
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

formats = xr.enumerate_swapchain_formats(session)
print("swapchain formats:", [hex(format) for format in formats])

views = xr.enumerate_view_configuration_views(
    instance, system_id, xr.ViewConfigurationType.PRIMARY_STEREO
)

swapchains = []
images = []
framebuffers = {}
for view in views:
    swapchain = xr.create_swapchain(
        session,
        xr.SwapchainCreateInfo(
            usage_flags=xr.SwapchainUsageFlags.COLOR_ATTACHMENT_BIT
            | xr.SwapchainUsageFlags.SAMPLED_BIT,
            format=formats[0],
            sample_count=1,
            width=view.recommended_image_rect_width,
            height=view.recommended_image_rect_height,
            face_count=1,
            array_size=1,
            mip_count=1,
        ),
    )
    swapchains.append(swapchain)

    swapchain_images = xr.enumerate_swapchain_images(
        swapchain, xr.SwapchainImageOpenGLKHR
    )
    images.append(swapchain_images)
    print(
        f"swapchain {len(swapchains) - 1}: "
        f"{view.recommended_image_rect_width}x{view.recommended_image_rect_height}, "
        f"textures {[image.image for image in swapchain_images]}"
    )

    for image in swapchain_images:
        framebuffer = GL.glGenFramebuffers(1)
        GL.glBindFramebuffer(GL.GL_FRAMEBUFFER, framebuffer)
        GL.glFramebufferTexture2D(
            GL.GL_FRAMEBUFFER,
            GL.GL_COLOR_ATTACHMENT0,
            GL.GL_TEXTURE_2D,
            image.image,
            0,
        )
        status = GL.glCheckFramebufferStatus(GL.GL_FRAMEBUFFER)
        assert status == GL.GL_FRAMEBUFFER_COMPLETE, hex(status)
        framebuffers[image.image] = framebuffer
GL.glBindFramebuffer(GL.GL_FRAMEBUFFER, 0)

for frame in range(5):
    state = xr.wait_frame(session, xr.FrameWaitInfo())
    xr.begin_frame(session, xr.FrameBeginInfo())

    for eye, swapchain in enumerate(swapchains):
        index = xr.acquire_swapchain_image(swapchain, xr.SwapchainImageAcquireInfo())
        xr.wait_swapchain_image(
            swapchain, xr.SwapchainImageWaitInfo(timeout=xr.INFINITE_DURATION)
        )

        view = views[eye]
        GL.glBindFramebuffer(GL.GL_FRAMEBUFFER, framebuffers[images[eye][index].image])
        GL.glViewport(
            0, 0, view.recommended_image_rect_width, view.recommended_image_rect_height
        )
        GL.glClearColor(0.05 * eye, 0.1, 0.2 - 0.05 * eye, 1.0)
        GL.glClear(GL.GL_COLOR_BUFFER_BIT)

        GL.glUseProgram(program)
        GL.glUniform1f(angle_location, 0.4 * frame + 0.8 * eye)
        GL.glUniform3f(tint_location, 0.9 - 0.7 * eye, 0.6, 0.2 + 0.7 * eye)
        GL.glBindVertexArray(vao)
        GL.glDrawArrays(GL.GL_TRIANGLES, 0, 3)
        GL.glBindVertexArray(0)
        GL.glUseProgram(0)

        xr.release_swapchain_image(swapchain, xr.SwapchainImageReleaseInfo())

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

for swapchain in swapchains:
    xr.destroy_swapchain(swapchain)
xr.destroy_session(session)
xr.destroy_instance(instance)
glfw.terminate()
print("ok")
```

What the application does, in order:

- Asks for the pixel formats the runtime supports and picks the first one.
- Asks the runtime for the recommended image size of each view, and creates one swapchain per view at that size.
- Enumerates the images of each swapchain, and checks each one by attaching it to an OpenGL framebuffer. A texture the driver will not accept as a render target would fail `glCheckFramebufferStatus` here.
- Each frame, for each eye, acquires an image, waits for it, draws the triangle into it, and releases it. At the end of the frame it calls `xrEndFrame` with `layer_count=0`, because this runtime has no layers yet.

Build and run:

```bash
cargo build
python test.py
```

You should see:

```
OpenGL: 3.3.0 NVIDIA 592.00
state: IDLE at 1000000000ns
state: READY at 1000008900ns
state: SYNCHRONIZED at 1000115200ns
state: VISIBLE at 1000116000ns
state: FOCUSED at 1000116600ns
swapchain formats: ['0x8c43']
swapchain 0: 2064x2208, textures [1, 2, 3]
swapchain 1: 2064x2208, textures [4, 5, 6]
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

The texture names are the driver's, so they differ from machine to machine, and the OpenGL version line says whatever your driver reports. The frames are one period apart because nothing reads the images back yet.

The application drew the triangle into six textures the runtime created, and nothing came of it. The frames ended with no layers, so the runtime dropped them, and every release it recorded went nowhere. Nothing is written to disk. The next chapter reads the released images and turns each frame into files.

!!! Tip

    The error paths are all reachable from Python. `xr.create_swapchain` with `format=0x8058` returns `XR_ERROR_SWAPCHAIN_FORMAT_UNSUPPORTED`, a width above 2064 returns `XR_ERROR_VALIDATION_FAILURE`, `face_count=6` returns `XR_ERROR_FEATURE_UNSUPPORTED`, and acquiring four images in a row from a swapchain with three returns `XR_ERROR_CALL_ORDER_INVALID`.

## Rules that will matter later

- **The image count is not the application's choice.** The runtime picks it, the application asks how many it got, and a renderer that assumes two images is a renderer that breaks on a runtime that chose three.
- **Acquire, wait, release is a pipeline.** Acquire only names an image. Wait is where the runtime may block, and it is what keeps the application from writing over a frame that is still being read.
- **The image outlives the release.** After `xrReleaseSwapchainImage` the runtime owns the image until the application acquires it again. A runtime that reads it later, or from another thread, has to fence the graphics API first.
- **Destroy has to drain.** The specification says all submitted graphics commands that refer to a swapchain must have finished before `xrDestroySwapchain`, which is why the Vulkan and Metal bindings will need a wait here and OpenGL does not.
- **A sub-image is a rectangle, not a swapchain.** One image can feed more than one view, so the view's pixels are named separately from the image they live in.

## What is still missing

The application draws, and the runtime keeps the textures and the release state, but no frame has anything to show yet. It ends with no layers, and the runtime does not read the images it was given. The next chapter reads the released images at `xrEndFrame` and writes each one out as a file.
