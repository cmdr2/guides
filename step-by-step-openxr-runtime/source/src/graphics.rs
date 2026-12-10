//! The graphics API the application renders with, and where the runtime puts the result.
//!
//! `xrCreateSession` takes a graphics binding in its `next` chain, and every image the runtime
//! hands out afterwards is in that API's terms: a texture for OpenGL, an `MTLTexture` for Metal, a
//! `VkImage` for Vulkan. This runtime knows one API, OpenGL, which works on Windows, Linux and
//! macOS.
//!
//! The module also holds the handful of OpenGL calls that API needs, and the output that turns the
//! images of a finished frame into files. The output is here because it has nothing to say yet:
//! once the runtime composites instead of dumping, it will have a file of its own.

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
    if !instance::exists(instance) {
        return xr::Result::ERROR_HANDLE_INVALID;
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

/// `GL_TEXTURE_2D`, the target for every texture a swapchain holds.
pub const TEXTURE_2D: u32 = 0x0DE1;
/// `GL_SRGB8_ALPHA8`, the format we hand out and the only one we accept back.
pub const SRGB8_ALPHA8: i32 = 0x8C43;
/// `GL_RGBA`, the pixel format for uploads and read backs.
pub const RGBA: u32 = 0x1908;
/// `GL_UNSIGNED_BYTE`, the pixel type for uploads and read backs.
pub const UNSIGNED_BYTE: u32 = 0x1401;
const TEXTURE_MIN_FILTER: u32 = 0x2801;
const TEXTURE_MAG_FILTER: u32 = 0x2800;
const LINEAR: i32 = 0x2601;
const NO_ERROR: u32 = 0;

#[cfg_attr(target_os = "windows", link(name = "opengl32"))]
#[cfg_attr(target_os = "macos", link(name = "OpenGL", kind = "framework"))]
#[cfg_attr(all(unix, not(target_os = "macos")), link(name = "GL"))]
unsafe extern "C" {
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
        glBindTexture(TEXTURE_2D, texture);
        // Sampling is never minified in a swapchain, but a texture without filters is not
        // complete, and an incomplete texture is an error to draw from.
        glTexParameteri(TEXTURE_2D, TEXTURE_MIN_FILTER, LINEAR);
        glTexParameteri(TEXTURE_2D, TEXTURE_MAG_FILTER, LINEAR);
        glTexImage2D(
            TEXTURE_2D,
            0,
            SRGB8_ALPHA8,
            width as i32,
            height as i32,
            0,
            RGBA,
            UNSIGNED_BYTE,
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
        glBindTexture(TEXTURE_2D, texture);
        glGetTexImage(
            TEXTURE_2D,
            0,
            RGBA,
            UNSIGNED_BYTE,
            pixels.as_mut_ptr().cast(),
        );
    }
    check("reading a texture");

    // OpenGL puts the first row of an image at the bottom, because the specification says the
    // bottom left corner of a swapchain image is its origin. Every file format puts it at the
    // top, so the rows are reversed on the way out.
    let row = width as usize * 4;
    for top in 0..height as usize / 2 {
        let bottom = height as usize - 1 - top;
        let (first, second) = pixels.split_at_mut(bottom * row);
        first[top * row..top * row + row].swap_with_slice(&mut second[..row]);
    }
}

/// Logs the OpenGL errors the driver is holding, oldest first.
fn check(what: &str) {
    loop {
        let error = unsafe { glGetError() };
        if error == NO_ERROR {
            return;
        }
        log::error!("OpenGL error {error:#x} while {what}");
    }
}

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
            pixels: vec![0; width as usize * height as usize * 4],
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
