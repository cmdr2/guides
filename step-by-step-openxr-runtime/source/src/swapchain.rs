//! Swapchains: the images an application renders into, and the runtime reads from.
//!
//! A swapchain owns a small set of textures and lends them out one at a time. The application
//! acquires an image, renders into it, and releases it. The runtime reads the last released image
//! when the frame is submitted, and may read it until the application acquires it again.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex};

use openxr_sys as xr;
use xr::Handle;

use crate::graphics::{self, Graphics, Image};
use crate::session;
use crate::system;
use crate::utils::Registry;

/// How many images a swapchain holds.
///
/// The specification leaves the number to the runtime. Three is the usual answer: the application
/// draws into one while the runtime still reads another, and one is spare.
const IMAGE_COUNT: usize = 3;

/// The order swapchains were created in, so a frame's images come out in the order the
/// application made them.
static CREATED: AtomicU64 = AtomicU64::new(0);

/// Everything the runtime remembers about one swapchain.
#[derive(Debug)]
pub struct Swapchain {
    pub session: xr::Session,
    /// The position of this swapchain among the session's, which names the written pictures.
    order: u64,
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
            order: CREATED.fetch_add(1, Ordering::Relaxed),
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

/// Removes every swapchain that belongs to `session` and frees its textures.
pub fn destroy_all(session: xr::Session) {
    for swapchain in SWAPCHAINS.remove_all(|swapchain| swapchain.session == session) {
        for texture in &swapchain.textures {
            graphics::delete_texture(*texture);
        }
    }
}

/// Reads back the images the session's swapchains released since the last frame.
///
/// A finished frame does not name its images yet, because it carries no composition layers. Until
/// it does, the runtime takes what the application handed over, in the order the swapchains were
/// created, which is why the written files are numbered rather than named.
pub fn take_frame_images(session: xr::Session) -> Vec<Image> {
    let mut swapchains = SWAPCHAINS.select(|swapchain| swapchain.session == session);
    swapchains.sort_by_key(|swapchain| swapchain.order);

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

    unsafe { *formats = graphics::SRGB8_ALPHA8 as i64 };
    xr::Result::SUCCESS
}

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
    if create_info.format != graphics::SRGB8_ALPHA8 as i64 {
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
