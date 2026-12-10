//! The system: the hardware a session is created against.
//!
//! A system is a set of devices the runtime can drive together. An application picks one by form
//! factor, gets an `XrSystemId` back, and asks it what it can render before creating a session.

use openxr_sys as xr;

use crate::instance;

/// The size of one eye's panel in the demo headset, in pixels.
///
/// A real runtime asks the platform driver for these. Nothing here is measured, so the numbers
/// are borrowed from a common headset to make the output of the examples look plausible.
const PANEL_WIDTH: u32 = 2064;
const PANEL_HEIGHT: u32 = 2208;

/// One set of XR devices, as far as the runtime is concerned.
///
/// The demo runtime describes a single head mounted display and invents it. There is no device
/// behind these values yet, so the list of systems is a constant.
#[derive(Clone, Debug)]
pub struct System {
    pub form_factor: xr::FormFactor,
    pub view_configurations: Vec<ViewConfiguration>,
}

/// One of the view configurations a system supports, with its views.
#[derive(Clone, Debug)]
pub struct ViewConfiguration {
    pub view_configuration_type: xr::ViewConfigurationType,
    /// One entry per view, in the order the configuration type defines.
    pub views: Vec<View>,
}

/// The size and sample count a single view can be rendered at.
///
/// This is our own type rather than `XrViewConfigurationView` because two of its fields belong to
/// the application: the structure type, and the chain the application may have attached to it.
#[derive(Clone, Copy, Debug)]
pub struct View {
    pub recommended_image_rect_width: u32,
    pub max_image_rect_width: u32,
    pub recommended_image_rect_height: u32,
    pub max_image_rect_height: u32,
    pub recommended_swapchain_sample_count: u32,
    pub max_swapchain_sample_count: u32,
}

impl View {
    /// A view that can be rendered at one fixed size, with no multisampling.
    fn new(width: u32, height: u32) -> Self {
        Self {
            recommended_image_rect_width: width,
            max_image_rect_width: width,
            recommended_image_rect_height: height,
            max_image_rect_height: height,
            // The runtime does not render anything yet, so it asks for no multisampling. The
            // swapchain chapter is where a real value starts to matter.
            recommended_swapchain_sample_count: 1,
            max_swapchain_sample_count: 1,
        }
    }
}

/// The systems every instance offers.
///
/// An `XrSystemId` is the position of an entry in this list plus one, which keeps zero free for
/// `XR_NULL_SYSTEM_ID`. Any other value is not a system we know.
pub fn supported() -> Vec<System> {
    vec![System {
        form_factor: xr::FormFactor::HEAD_MOUNTED_DISPLAY,
        view_configurations: vec![ViewConfiguration {
            view_configuration_type: xr::ViewConfigurationType::PRIMARY_STEREO,
            // Left eye first, then right eye, as the specification requires for stereo.
            views: vec![
                View::new(PANEL_WIDTH, PANEL_HEIGHT),
                View::new(PANEL_WIDTH, PANEL_HEIGHT),
            ],
        }],
    }]
}

impl System {
    /// The largest image any of this system's views accepts.
    pub fn max_image_rect(&self) -> Option<(u32, u32)> {
        self.view_configurations
            .iter()
            .flat_map(|configuration| &configuration.views)
            .map(|view| (view.max_image_rect_width, view.max_image_rect_height))
            .max()
    }

    /// Finds the configuration of a given type, if this system supports it.
    pub fn view_configuration(
        &self,
        view_configuration_type: xr::ViewConfigurationType,
    ) -> Option<&ViewConfiguration> {
        self.view_configurations
            .iter()
            .find(|configuration| configuration.view_configuration_type == view_configuration_type)
    }
}

/// Looks up the system an id refers to.
///
/// Systems belong to the instance that reported them, so the id alone is not enough. Every
/// function that takes one takes the instance alongside it, and this checks the pair. The two
/// failures are different errors, because an application can tell them apart.
pub fn get(instance: xr::Instance, system_id: xr::SystemId) -> Result<System, xr::Result> {
    let instance_obj = instance::get(instance).ok_or(xr::Result::ERROR_HANDLE_INVALID)?;

    usize::try_from(system_id.into_raw())
        .ok()
        .and_then(|index| index.checked_sub(1))
        .and_then(|index| instance_obj.systems.get(index))
        .cloned()
        .ok_or(xr::Result::ERROR_SYSTEM_INVALID)
}

pub unsafe extern "system" fn get_system(
    instance: xr::Instance,
    get_info: *const xr::SystemGetInfo,
    system_id: *mut xr::SystemId,
) -> xr::Result {
    if get_info.is_null() || system_id.is_null() {
        return xr::Result::ERROR_VALIDATION_FAILURE;
    }
    unsafe { *system_id = xr::SystemId::NULL };

    let Some(instance_obj) = instance::get(instance) else {
        return xr::Result::ERROR_HANDLE_INVALID;
    };

    let get_info = unsafe { &*get_info };
    if get_info.ty != xr::SystemGetInfo::TYPE {
        log::error!("xrGetSystem: unexpected type in XrSystemGetInfo");
        return xr::Result::ERROR_VALIDATION_FAILURE;
    }

    // The form factor is the whole request. Answering from a fixed list means the same form
    // factor gets the same id every time.
    let found = instance_obj
        .systems
        .iter()
        .position(|system| system.form_factor == get_info.form_factor);
    let Some(index) = found else {
        log::error!(
            "xrGetSystem: form factor {:?} is not supported",
            get_info.form_factor
        );
        return xr::Result::ERROR_FORM_FACTOR_UNSUPPORTED;
    };

    let id = xr::SystemId::from_raw(index as u64 + 1);
    unsafe { *system_id = id };
    log::debug!("xrGetSystem: {:?} is system {id:?}", get_info.form_factor);
    xr::Result::SUCCESS
}

pub unsafe extern "system" fn enumerate_view_configurations(
    instance: xr::Instance,
    system_id: xr::SystemId,
    capacity: u32,
    count: *mut u32,
    view_configuration_types: *mut xr::ViewConfigurationType,
) -> xr::Result {
    if count.is_null() {
        return xr::Result::ERROR_VALIDATION_FAILURE;
    }
    let system = match get(instance, system_id) {
        Ok(system) => system,
        Err(error) => return error,
    };

    let total = system.view_configurations.len();
    unsafe { *count = total as u32 };

    // capacity == 0 is an app asking for the count
    if capacity == 0 {
        return xr::Result::SUCCESS;
    }
    if view_configuration_types.is_null() {
        return xr::Result::ERROR_VALIDATION_FAILURE;
    }
    if (capacity as usize) < total {
        return xr::Result::ERROR_SIZE_INSUFFICIENT;
    }

    for (index, configuration) in system.view_configurations.iter().enumerate() {
        unsafe {
            *view_configuration_types.add(index) = configuration.view_configuration_type;
        }
    }
    xr::Result::SUCCESS
}

pub unsafe extern "system" fn get_view_configuration_properties(
    instance: xr::Instance,
    system_id: xr::SystemId,
    view_configuration_type: xr::ViewConfigurationType,
    properties: *mut xr::ViewConfigurationProperties,
) -> xr::Result {
    if properties.is_null() {
        return xr::Result::ERROR_VALIDATION_FAILURE;
    }
    let system = match get(instance, system_id) {
        Ok(system) => system,
        Err(error) => return error,
    };

    let properties = unsafe { &mut *properties };
    if properties.ty != xr::ViewConfigurationProperties::TYPE {
        log::error!("xrGetViewConfigurationProperties: unexpected type");
        return xr::Result::ERROR_VALIDATION_FAILURE;
    }

    let Some(configuration) = system.view_configuration(view_configuration_type) else {
        log::error!(
            "xrGetViewConfigurationProperties: {view_configuration_type:?} is not supported"
        );
        return xr::Result::ERROR_VIEW_CONFIGURATION_TYPE_UNSUPPORTED;
    };

    properties.view_configuration_type = configuration.view_configuration_type;
    // A panel that does not move cannot change its field of view, so the application cannot ask
    // for a different one.
    properties.fov_mutable = xr::FALSE;
    xr::Result::SUCCESS
}

pub unsafe extern "system" fn enumerate_view_configuration_views(
    instance: xr::Instance,
    system_id: xr::SystemId,
    view_configuration_type: xr::ViewConfigurationType,
    capacity: u32,
    count: *mut u32,
    views: *mut xr::ViewConfigurationView,
) -> xr::Result {
    if count.is_null() {
        return xr::Result::ERROR_VALIDATION_FAILURE;
    }
    let system = match get(instance, system_id) {
        Ok(system) => system,
        Err(error) => return error,
    };

    let Some(configuration) = system.view_configuration(view_configuration_type) else {
        log::error!(
            "xrEnumerateViewConfigurationViews: {view_configuration_type:?} is not supported"
        );
        return xr::Result::ERROR_VIEW_CONFIGURATION_TYPE_UNSUPPORTED;
    };

    let total = configuration.views.len();
    unsafe { *count = total as u32 };

    if capacity == 0 {
        return xr::Result::SUCCESS;
    }
    if views.is_null() {
        return xr::Result::ERROR_VALIDATION_FAILURE;
    }
    if (capacity as usize) < total {
        return xr::Result::ERROR_SIZE_INSUFFICIENT;
    }

    for (index, view) in configuration.views.iter().enumerate() {
        let entry = unsafe { &mut *views.add(index) };
        entry.ty = xr::ViewConfigurationView::TYPE;
        // `next` is the application's chain, not ours. We have no extension structures to add, so
        // it is left exactly as the application passed it in.
        entry.recommended_image_rect_width = view.recommended_image_rect_width;
        entry.max_image_rect_width = view.max_image_rect_width;
        entry.recommended_image_rect_height = view.recommended_image_rect_height;
        entry.max_image_rect_height = view.max_image_rect_height;
        entry.recommended_swapchain_sample_count = view.recommended_swapchain_sample_count;
        entry.max_swapchain_sample_count = view.max_swapchain_sample_count;
    }

    xr::Result::SUCCESS
}
