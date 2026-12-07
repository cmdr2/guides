//! The OpenXR instance and everything that hangs off it.
//!
//! The instance is the object the application talks to first. It records what the application
//! asked for, and it is the parent of every other object the runtime will create.

use std::ffi::c_char;
use std::sync::LazyLock;

use openxr_sys as xr;
use xr::Handle;

use crate::utils::{self, Registry};
use crate::{RUNTIME_NAME, RUNTIME_VERSION, SUPPORTED_API_VERSION};

/// The extensions this runtime can enable. Empty until the graphics chapters add some.
const SUPPORTED_EXTENSIONS: &[&str] = &[];

/// Everything the runtime remembers about one instance.
///
/// Later chapters start reading these fields: the graphics code needs to know which extensions
/// were enabled, and sessions need the API version the application asked for.
#[derive(Debug)]
#[allow(dead_code)]
pub struct Instance {
    pub application_name: String,
    pub application_version: u32,
    pub engine_name: String,
    pub engine_version: u32,
    pub api_version: xr::Version,
    pub enabled_extensions: Vec<String>,
}

static INSTANCES: LazyLock<Registry<Instance>> = LazyLock::new(Registry::new);

/// Tells dispatch whether a handle belongs to us.
pub fn exists(instance: xr::Instance) -> bool {
    INSTANCES.get(instance.into_raw()).is_some()
}

pub unsafe extern "system" fn create_instance(
    create_info: *const xr::InstanceCreateInfo,
    instance_out: *mut xr::Instance,
) -> xr::Result {
    if create_info.is_null() || instance_out.is_null() {
        return xr::Result::ERROR_VALIDATION_FAILURE;
    }
    unsafe { *instance_out = xr::Instance::NULL };

    let create_info = unsafe { &*create_info };
    if create_info.ty != xr::InstanceCreateInfo::TYPE {
        log::error!("xrCreateInstance: unexpected type in XrInstanceCreateInfo");
        return xr::Result::ERROR_VALIDATION_FAILURE;
    }
    // No instance creation flags are defined yet, so a non-zero value can only be a mistake.
    if create_info.create_flags.into_raw() != 0 {
        log::error!("xrCreateInstance: XrInstanceCreateFlags must be 0");
        return xr::Result::ERROR_VALIDATION_FAILURE;
    }

    let application_info = &create_info.application_info;
    let application_name = unsafe { utils::read_string(&application_info.application_name) };
    if application_name.is_empty() {
        log::error!("xrCreateInstance: the application name must not be empty");
        return xr::Result::ERROR_NAME_INVALID;
    }
    let engine_name = unsafe { utils::read_string(&application_info.engine_name) };

    // We only implement OpenXR 1.0, so an application asking for 1.1 has to be turned away.
    let requested_version = application_info.api_version;
    if requested_version.major() != SUPPORTED_API_VERSION.major()
        || requested_version.minor() > SUPPORTED_API_VERSION.minor()
    {
        log::error!(
            "xrCreateInstance: application asked for OpenXR {requested_version}, we implement {SUPPORTED_API_VERSION}"
        );
        return xr::Result::ERROR_API_VERSION_UNSUPPORTED;
    }

    // We do not implement any API layers, so we cannot honour a request for one.
    let layers = unsafe {
        utils::read_string_list(
            create_info.enabled_api_layer_names,
            create_info.enabled_api_layer_count,
        )
    };
    if let Some(layer) = layers.first() {
        log::error!("xrCreateInstance: API layer {layer} is not available");
        return xr::Result::ERROR_API_LAYER_NOT_PRESENT;
    }

    // Extensions are enabled at instance creation. Asking for one we do not have is an error,
    // not a warning: the application would call functions that do not exist later on.
    let extensions = unsafe {
        utils::read_string_list(
            create_info.enabled_extension_names,
            create_info.enabled_extension_count,
        )
    };
    for extension in &extensions {
        if !SUPPORTED_EXTENSIONS.contains(&extension.as_str()) {
            log::error!("xrCreateInstance: extension {extension} is not supported");
            return xr::Result::ERROR_EXTENSION_NOT_PRESENT;
        }
    }

    log::info!(
        "xrCreateInstance: \"{}\" {} (OpenXR {}), engine \"{}\" {}, extensions {:?}",
        application_name,
        application_info.application_version,
        application_info.api_version,
        engine_name,
        application_info.engine_version,
        extensions,
    );

    let instance = Instance {
        application_name,
        application_version: application_info.application_version,
        engine_name,
        engine_version: application_info.engine_version,
        api_version: requested_version,
        enabled_extensions: extensions,
    };

    let handle = INSTANCES.insert(instance);
    unsafe { *instance_out = xr::Instance::from_raw(handle) };
    xr::Result::SUCCESS
}

pub unsafe extern "system" fn destroy_instance(instance: xr::Instance) -> xr::Result {
    let Some(destroyed) = INSTANCES.remove(instance.into_raw()) else {
        return xr::Result::ERROR_HANDLE_INVALID;
    };
    log::debug!("xrDestroyInstance: {destroyed:?}");
    xr::Result::SUCCESS
}

pub unsafe extern "system" fn get_instance_properties(
    instance: xr::Instance,
    properties: *mut xr::InstanceProperties,
) -> xr::Result {
    if properties.is_null() {
        return xr::Result::ERROR_VALIDATION_FAILURE;
    }
    if !exists(instance) {
        return xr::Result::ERROR_HANDLE_INVALID;
    }

    let properties = unsafe { &mut *properties };
    if properties.ty != xr::InstanceProperties::TYPE {
        log::error!("xrGetInstanceProperties: unexpected type in XrInstanceProperties");
        return xr::Result::ERROR_VALIDATION_FAILURE;
    }

    properties.runtime_version = RUNTIME_VERSION;
    utils::write_string(&mut properties.runtime_name, RUNTIME_NAME);
    xr::Result::SUCCESS
}

pub unsafe extern "system" fn enumerate_instance_extension_properties(
    layer_name: *const c_char,
    capacity: u32,
    count_out: *mut u32,
    properties: *mut xr::ExtensionProperties,
) -> xr::Result {
    if count_out.is_null() {
        return xr::Result::ERROR_VALIDATION_FAILURE;
    }

    // Extensions belong to the runtime or to an API layer. We only report our own, so asking
    // about a layer is an error rather than an empty list.
    if !layer_name.is_null() {
        return xr::Result::ERROR_API_LAYER_NOT_PRESENT;
    }

    let total = SUPPORTED_EXTENSIONS.len();
    unsafe { *count_out = total as u32 };

    // A capacity of zero is how applications ask how much room they need.
    if capacity == 0 {
        return xr::Result::SUCCESS;
    }
    if properties.is_null() {
        return xr::Result::ERROR_VALIDATION_FAILURE;
    }

    let count = (capacity as usize).min(total);
    for (index, extension) in SUPPORTED_EXTENSIONS.iter().take(count).enumerate() {
        let entry = unsafe { &mut *properties.add(index) };
        entry.ty = xr::ExtensionProperties::TYPE;
        entry.next = std::ptr::null_mut();
        entry.extension_version = 1;
        utils::write_string(&mut entry.extension_name, extension);
    }

    if (capacity as usize) < total {
        xr::Result::ERROR_SIZE_INSUFFICIENT
    } else {
        xr::Result::SUCCESS
    }
}

pub unsafe extern "system" fn enumerate_api_layer_properties(
    _capacity: u32,
    count_out: *mut u32,
    _properties: *mut xr::ApiLayerProperties,
) -> xr::Result {
    if count_out.is_null() {
        return xr::Result::ERROR_VALIDATION_FAILURE;
    }

    // This runtime ships no API layers. A loader is not allowed to call this function, but
    // applications can, so it still has to answer.
    unsafe { *count_out = 0 };
    xr::Result::SUCCESS
}

pub unsafe extern "system" fn result_to_string(
    instance: xr::Instance,
    value: xr::Result,
    buffer: *mut c_char,
) -> xr::Result {
    if buffer.is_null() {
        return xr::Result::ERROR_VALIDATION_FAILURE;
    }
    if !exists(instance) {
        return xr::Result::ERROR_HANDLE_INVALID;
    }

    let buffer = unsafe { std::slice::from_raw_parts_mut(buffer, xr::MAX_RESULT_STRING_SIZE) };
    utils::write_string(buffer, &result_name(value));
    xr::Result::SUCCESS
}

pub unsafe extern "system" fn structure_type_to_string(
    instance: xr::Instance,
    value: xr::StructureType,
    buffer: *mut c_char,
) -> xr::Result {
    if buffer.is_null() {
        return xr::Result::ERROR_VALIDATION_FAILURE;
    }
    if !exists(instance) {
        return xr::Result::ERROR_HANDLE_INVALID;
    }

    let buffer = unsafe { std::slice::from_raw_parts_mut(buffer, xr::MAX_STRUCTURE_NAME_SIZE) };
    utils::write_string(buffer, &structure_type_name(value));
    xr::Result::SUCCESS
}

/// Turns a result code into a string.
///
/// The specification asks for the literal name of the value, and for a generic name when the
/// value is not one it defines: `XR_UNKNOWN_SUCCESS_` or `XR_UNKNOWN_FAILURE_` plus the number.
fn result_name(value: xr::Result) -> String {
    // openxr-sys knows the name of every result code and prints the number when it has no name.
    let debug = format!("{value:?}");
    if debug.starts_with(|character: char| character.is_ascii_digit() || character == '-') {
        if value.into_raw() >= 0 {
            format!("XR_UNKNOWN_SUCCESS_{debug}")
        } else {
            format!("XR_UNKNOWN_FAILURE_{debug}")
        }
    } else {
        format!("XR_{debug}")
    }
}

/// Same idea as [`result_name`], for structure types.
fn structure_type_name(value: xr::StructureType) -> String {
    let debug = format!("{value:?}");
    if debug.starts_with(|character: char| character.is_ascii_digit() || character == '-') {
        format!("XR_UNKNOWN_STRUCTURE_TYPE_{debug}")
    } else {
        format!("XR_{debug}")
    }
}
