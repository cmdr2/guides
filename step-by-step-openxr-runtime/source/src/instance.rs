//! The OpenXR instance and everything that hangs off it.
//!
//! The instance is the object the application talks to first. It records what the application
//! asked for, and it is the parent of every other object the runtime will create.

use std::ffi::c_char;
use std::sync::{Arc, LazyLock};

use openxr_sys as xr;
use xr::Handle;

use crate::system::System;
use crate::utils::{self, Registry};
use crate::{RUNTIME_NAME, RUNTIME_VERSION, SUPPORTED_API_VERSION, events, session, system};

/// The extensions this runtime can enable. Empty until the graphics chapters add some.
const SUPPORTED_EXTENSIONS: &[&str] = &[];

/// Everything the runtime remembers about one instance.
///
/// The systems are fixed when the instance is created, and the event queue is filled by later
/// chapters as things happen. Both are per instance: every function that reports a system or an
/// event takes the instance it belongs to.
#[derive(Debug)]
#[allow(dead_code)]
pub struct Instance {
    pub app_name: String,
    pub app_version: u32,
    pub engine_name: String,
    pub engine_version: u32,
    pub api_version: xr::Version,
    pub enabled_extensions: Vec<String>,
    pub systems: Vec<System>,
    pub events: events::Queue,
}

static INSTANCES: LazyLock<Registry<Instance>> = LazyLock::new(Registry::new);

/// Tells dispatch whether a handle belongs to us.
pub fn exists(instance: xr::Instance) -> bool {
    INSTANCES.get(instance.into_raw()).is_some()
}

/// Finds the instance a handle refers to, or nothing if we never handed it out.
pub fn get(instance: xr::Instance) -> Option<Arc<Instance>> {
    INSTANCES.get(instance.into_raw())
}

pub unsafe extern "system" fn create_instance(
    create_info: *const xr::InstanceCreateInfo,
    instance: *mut xr::Instance,
) -> xr::Result {
    if create_info.is_null() || instance.is_null() {
        return xr::Result::ERROR_VALIDATION_FAILURE;
    }
    unsafe { *instance = xr::Instance::NULL };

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

    let app_info = &create_info.application_info;
    let app_name = unsafe { utils::read_string(&app_info.application_name) };
    if app_name.is_empty() {
        log::error!("xrCreateInstance: the application name must not be empty");
        return xr::Result::ERROR_NAME_INVALID;
    }
    let engine_name = unsafe { utils::read_string(&app_info.engine_name) };

    // We only implement OpenXR 1.0, so an application asking for 1.1 has to be turned away.
    let requested_version = app_info.api_version;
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
        app_name,
        app_info.application_version,
        requested_version,
        engine_name,
        app_info.engine_version,
        extensions,
    );

    let handle = INSTANCES.insert(Instance {
        app_name,
        app_version: app_info.application_version,
        engine_name,
        engine_version: app_info.engine_version,
        api_version: requested_version,
        enabled_extensions: extensions,
        systems: system::supported(),
        events: events::Queue::default(),
    });
    unsafe { *instance = xr::Instance::from_raw(handle) };
    xr::Result::SUCCESS
}

pub unsafe extern "system" fn destroy_instance(instance: xr::Instance) -> xr::Result {
    // Everything the instance owns goes with it, starting with its sessions.
    session::destroy_all(instance);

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
    count: *mut u32,
    properties: *mut xr::ExtensionProperties,
) -> xr::Result {
    if count.is_null() {
        return xr::Result::ERROR_VALIDATION_FAILURE;
    }

    // Extensions belong to the runtime or to an API layer. We only report our own, so asking
    // about a layer is an error rather than an empty list.
    if !layer_name.is_null() {
        return xr::Result::ERROR_API_LAYER_NOT_PRESENT;
    }

    let total = SUPPORTED_EXTENSIONS.len();
    unsafe { *count = total as u32 };

    // capacity == 0 is an app asking for the count
    if capacity == 0 {
        return xr::Result::SUCCESS;
    }
    if properties.is_null() {
        return xr::Result::ERROR_VALIDATION_FAILURE;
    }

    let count = capacity as usize;
    if count < total {
        return xr::Result::ERROR_SIZE_INSUFFICIENT;
    }

    for (index, extension) in SUPPORTED_EXTENSIONS.iter().enumerate() {
        let entry = unsafe { &mut *properties.add(index) };
        entry.ty = xr::ExtensionProperties::TYPE;
        entry.next = std::ptr::null_mut();
        entry.extension_version = 1;
        utils::write_string(&mut entry.extension_name, extension);
    }

    xr::Result::SUCCESS
}
