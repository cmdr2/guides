# 9. Graphics and swapchains

Every chapter so far has been plumbing. There is an instance, a system, a session, a view configuration, and a [frame loop](08-frame-loop.md) that turns at the right rate. This is the chapter where the runtime finally lets an application draw something.

An application cannot render until it has two things: a graphics binding to say which API it draws with, and a swapchain to hand it textures of the right size. This chapter adds both, and uses OpenGL as the graphics API. The runtime creates the textures, the application renders into them, and the runtime reads them back when the frame is submitted. The runtime doesn't have a physical device to render to yet, so it just saves the rendered textures as PNG files.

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
//! The graphics API the application renders with, and where the runtime puts the result.
//!
//! `xrCreateSession` takes a graphics binding in its `next` chain, and every image the runtime
//! hands out afterwards is in that API's terms: a texture for OpenGL, an `MTLTexture` for Metal, a
//! `VkImage` for Vulkan. This runtime knows one API, OpenGL, which works on Windows, Linux and
//! macOS.
//!
//! The module also holds the handful of OpenGL calls that API needs, and the output that turns the
//! images of a finished frame into files.

use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};

use openxr_sys as xr;

use crate::{instance, system};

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

The imports at the top of the file grow too, because the frame now hands its images to the output and the output is the only thing that has the readback:

```rust
use crate::graphics::{self, Graphics};
use crate::swapchain;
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
    // bottom left corner of a swapchain image is its origin. Every file format puts it at the
    // top, so the rows are reversed on the way out.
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

The row reversal is required because the OpenGL extension says the runtime must treat the bottom left corner of a swapchain image as the origin, so an application renders with the origin at the bottom left. A PNG has its first row at the top. Reading straight into the image and writing it out would produce every frame upside down.

## What's a swapchain?

A swapchain is a set of images the runtime creates for the application to draw into. The application never draws to the display itself. It draws into a swapchain image, and the runtime takes that image for the frame it is building. The images are in the session's graphics API: textures for OpenGL, `VkImage` objects for Vulkan.

The runtime owns the images and the application borrows them. All the images of a swapchain have the same size and format, and the runtime picks how many there are. A stereo session usually has one swapchain per eye, at the size that eye's view recommends.

## Swapchain formats

Before an application can create a swapchain it has to ask which pixel formats the runtime supports. Add `src/swapchain.rs` with its imports:

```rust
use std::collections::VecDeque;
use std::sync::{Arc, LazyLock, Mutex};

use openxr_sys as xr;
use xr::Handle;

use crate::graphics::{self, Graphics, Image};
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
    /// Set when an image was released since the runtime last read the swapchain.
    fresh: bool,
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
                fresh: false,
            }),
        }
    }

    /// Takes the image the application released since the runtime last looked, if there is one.
    fn take_release(&self) -> Option<usize> {
        let mut state = self.state.lock().unwrap();
        if !state.fresh {
            return None;
        }
        state.fresh = false;
        state.released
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

The specification leaves the number of images in a swapchain to the runtime. Most runtimes pick three, and the reason is the compositor. It can hold the last two frames the application submitted: the newest one goes to the display, and the one before it is what the compositor compares against to see how the picture moved. That comparison is what reprojection uses to show a frame the application has not delivered yet. The third image is the one the application draws into while those two are held. With two, it would have to wait for the compositor to let go of one first.

More images do not add latency. A swapchain is not a queue. `xrEndFrame` takes the image the application released last, so an older released image is simply never shown. The extra image is room to work, so the application can render while the compositor is still reading another one.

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

The three functions the frame loop uses are one state machine per swapchain.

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
    state.fresh = true;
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

    /// Every object that matches, copied out of the registry, for the calls that work on a whole
    /// collection. The lock is not held while the caller uses them.
    pub fn select(&self, mut matches: impl FnMut(&T) -> bool) -> Vec<Arc<T>> {
        self.objects
            .lock()
            .unwrap()
            .values()
            .filter(|object| matches(object))
            .cloned()
            .collect()
    }
```

`select` is there for the frame, which has to look at every swapchain of the session at once.

## The first real pixels

The runtime now has the application's textures at the end of the frame, and nothing to do with them. That is what the output is for.

Reading back happens in `xrEndFrame`, after the frame has been validated. A new function in `src/swapchain.rs` collects the images:

```rust
/// Reads back the images the session's swapchains released since the last frame.
///
/// A finished frame does not name its images yet, because it carries no composition layers. Until
/// it does, the runtime takes whatever the application released, in whatever order the registry
/// returns the session's swapchains from. That is why the written files are numbered, and why the
/// number does not fix which eye it is.
pub fn take_frame_images(session: xr::Session) -> Vec<Image> {
    let swapchains = SWAPCHAINS.select(|swapchain| swapchain.session == session);

    let mut images = Vec::new();
    for swapchain in swapchains {
        let Some(index) = swapchain.take_release() else {
            continue;
        };
        let mut image = Image::new(swapchain.width, swapchain.height);
        graphics::read_texture(
            swapchain.textures[index],
            swapchain.width,
            swapchain.height,
            &mut image.pixels,
        );
        images.push(image);
    }
    images
}
```

At the end of `xrEndFrame`, in place of the log line that stood there, the session lock is released and the images are read:

```rust
    drop(state);

    // A finished frame does not name its images yet, because it carries no layers. Until it does,
    // the runtime reads back whatever the application released, and the output writes it out.
    let images = swapchain::take_frame_images(session);
    graphics::present(&images);

    log::debug!(
        "xrEndFrame: display time {}, {} layers, {} images",
        end_info.display_time.as_nanos(),
        end_info.layer_count,
        images.len()
    );
    xr::Result::SUCCESS
```

The output numbers the files itself, because it is the only place that knows how many it has written. The rest of the same file is the output:

```rust
/// One image of a frame, in memory, eight bits per channel.
pub struct Image {
    pub width: u32,
    pub height: u32,
    /// RGBA, rows top to bottom, four bytes per pixel, no padding between rows.
    pub pixels: Vec<u8>,
}

impl Image {
    pub fn new(width: u32, height: u32) -> Self {
        Self {
            width,
            height,
            pixels: vec![0; (width as usize) * (height as usize) * 4],
        }
    }
}

/// The output the runtime uses, made once from the environment when the first frame arrives.
static OUTPUT: LazyLock<Mutex<Output>> = LazyLock::new(|| Mutex::new(Output::from_env()));

struct Output {
    directory: PathBuf,
    /// How many frames to write, so that a run that is left going does not fill the disk. Zero
    /// turns the files off, which is the quickest way to see the frame loop at full speed.
    limit: u64,
    written: u64,
}

impl Output {
    fn from_env() -> Self {
        let directory = std::env::var_os("XR_OUTPUT_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("output"));
        let limit = std::env::var("XR_OUTPUT_LIMIT")
            .ok()
            .and_then(|value| value.parse().ok())
            .unwrap_or(10);

        if let Err(error) = std::fs::create_dir_all(&directory) {
            log::error!("output: cannot create {}: {error}", directory.display());
        }

        Self {
            directory,
            limit,
            written: 0,
        }
    }

    fn present(&mut self, images: &[Image]) {
        if self.written >= self.limit {
            if self.written == self.limit {
                log::info!(
                    "output: {} frames written, the rest are dropped",
                    self.limit
                );
                // One past the limit is enough to know the message has been logged.
                self.written += 1;
            }
            return;
        }

        // The number of frames written so far is also the number in the file name.
        let index = self.written;
        self.written += 1;

        for (eye, image) in images.iter().enumerate() {
            let path = self.directory.join(format!("frame-{index:06}-{eye}.png"));
            match write_png(&path, image) {
                Ok(()) => log::debug!(
                    "output: {} ({}x{})",
                    path.display(),
                    image.width,
                    image.height
                ),
                Err(error) => log::error!("output: cannot write {}: {error}", path.display()),
            }
        }
    }
}

fn write_png(path: &Path, image: &Image) -> Result<(), Box<dyn std::error::Error>> {
    let file = std::fs::File::create(path)?;
    let mut encoder = png::Encoder::new(std::io::BufWriter::new(file), image.width, image.height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    // The pixels are colour managed, so say so instead of leaving the viewer to guess.
    encoder.set_source_srgb(png::SrgbRenderingIntent::Perceptual);
    // The pictures are mostly flat colour, so the fast setting already compresses them well.
    // Waiting for the small files a slow setting would give is time the frame loop does not have.
    encoder.set_compression(png::Compression::Fast);

    let mut writer = encoder.write_header()?;
    writer.write_image_data(&image.pixels)?;
    Ok(())
}

/// Hands the images of one finished frame to the output.
pub fn present(images: &[Image]) {
    OUTPUT.lock().unwrap().present(images);
}
```

Two knobs, both from the environment:

- `XR_OUTPUT_DIR` is where the files go, `output` by default.
- `XR_OUTPUT_LIMIT` is how many frames to write, ten by default, and `0` turns writing off.

!!! Warning "Tech Debt"

    The runtime reads back whatever the application released, because a frame with no layers does not say which image belongs to which view. The images come out in the order the swapchain map returns them, so the number in a file name does not fix which eye it is, and the two can swap numbers between runs. That is the next chapter's job. Until then nothing here checks that the two images come from the same frame or that the application submitted them at all.

## Dispatch

Eight names in `instance_function`, next to `xrRequestExitSession`, in `src/lib.rs`:

```rust
        "xrGetOpenGLGraphicsRequirementsKHR" => graphics::get_open_gl_graphics_requirements,
        "xrEnumerateSwapchainFormats" => swapchain::enumerate_swapchain_formats,
        "xrCreateSwapchain" => swapchain::create_swapchain,
        "xrDestroySwapchain" => swapchain::destroy_swapchain,
        "xrEnumerateSwapchainImages" => swapchain::enumerate_swapchain_images,
        "xrAcquireSwapchainImage" => swapchain::acquire_swapchain_image,
        "xrWaitSwapchainImage" => swapchain::wait_swapchain_image,
        "xrReleaseSwapchainImage" => swapchain::release_swapchain_image,
```

and the two new modules in `src/lib.rs`, which keeps the list alphabetical:

```rust
mod events;
mod graphics;
mod instance;
mod session;
mod swapchain;
mod system;
mod utils;
```

with `png` added to the dependencies:

```toml
[dependencies]
env_logger = "0.11"
log = "0.4"
openxr-sys = "0.14"
png = "0.18"
```

Compressing a 2064 by 2208 image in a debug build takes about a sixth of a second, which is longer than a frame interval. Dependencies can be optimized separately, so add this to the bottom of `Cargo.toml`:

```toml
# Dependencies are built optimized even in a debug build. Compressing a PNG at the panel's
# resolution is slow enough when unoptimized that it would dominate the frame loop.
[profile.dev.package."*"]
opt-level = 2
```

## Build and test

The test application now needs an OpenGL context and a way to draw:

```bash
pip install glfw PyOpenGL
```

Replace `test.py`:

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
frame 1: display time 1222222210
frame 2: display time 1466666652
frame 3: display time 1711111094
frame 4: display time 1944444425
state: STOPPING at 2174863000ns
state: IDLE at 2174972300ns
state: EXITING at 2174973100ns
ok
```

The texture names are the driver's, so they differ from machine to machine, and the OpenGL version line says whatever your driver reports.

The five frames are about 200 milliseconds apart, not 11. The frame loop is still throttling at 90 Hz, but the runtime spends longer than that writing two 2064 by 2208 PNGs at the end of every frame, so each frame misses the next interval and starts at the one after it. Set `XR_OUTPUT_LIMIT=0` and the display times fall back to one period apart.

```bash
ls output
```

```
frame-000000-0.png  frame-000000-1.png
frame-000001-0.png  frame-000001-1.png
...
```

The `-0` and `-1` are the two eyes, but which eye gets which number is not fixed. With no layers the runtime has no view to name them by, so the number follows the order the swapchain map happens to return. The two files can swap numbers from one run to the next.

Open one. It is orange on dark blue, with a triangle at the angle the shader was given, and the two eyes are tinted differently. The application drew it into a texture the runtime created, and the runtime read it back and wrote it out.

!!! Tip

    Change the colour in the fragment shader and run again. Nothing in the runtime knows what a triangle is, and the pictures change anyway: that is the shape of the contract. The runtime hands out images, and what is in them is the application's business.

!!! Tip

    The error paths are all reachable from Python. `xr.create_swapchain` with `format=0x8058` returns `XR_ERROR_SWAPCHAIN_FORMAT_UNSUPPORTED`, a width above 2064 returns `XR_ERROR_VALIDATION_FAILURE`, `face_count=6` returns `XR_ERROR_FEATURE_UNSUPPORTED`, and acquiring four images in a row from a swapchain with three returns `XR_ERROR_CALL_ORDER_INVALID`.

## Rules that will matter later

- **The binding is chosen once.** Everything the runtime allocates afterwards is in that API's terms, which is why the binding arrives at `xrCreateSession` and nowhere else.
- **The image count is not the application's choice.** The runtime picks it, the application asks how many it got, and a renderer that assumes two images is a renderer that breaks on a runtime that chose three.
- **Acquire, wait, release is a pipeline.** Acquire only names an image. Wait is where the runtime may block, and it is what keeps the application from writing over a frame that is still being read.
- **The image outlives the release.** After `xrReleaseSwapchainImage` the runtime owns the image until the application acquires it again. A runtime that reads it later, or from another thread, has to fence the graphics API first.
- **Destroy has to drain.** The specification says all submitted graphics commands that refer to a swapchain must have finished before `xrDestroySwapchain`, which is why the Vulkan and Metal bindings will need a wait here and OpenGL does not.
- **The format has to match on the way out.** The runtime interprets the image as the format it handed out. Reading back as `GL_RGBA` when the texture is sRGB is fine, because the bytes are the same; treating them as linear would not be.

## What is still missing

The pictures are real, but the runtime does not know what they are. It has two images with no idea which is the left eye, where the eye was pointing, or what its field of view is, so it cannot compose them, and it cannot put anything in front of the user except a file. The next chapter adds reference spaces, `xrLocateViews` and projection layers: the three things a frame needs before it can say what it means.
