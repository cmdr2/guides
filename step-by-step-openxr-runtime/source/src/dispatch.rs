//! `xrGetInstanceProcAddr` and the table of entry points behind it.
//!
//! The loader never links against our functions directly. It asks for them by name, and it only
//! asks for names the application is allowed to call: core functions, plus functions that belong
//! to extensions the application enabled when it created its instance.

use std::ffi::c_char;

use openxr_sys as xr;
use xr::Handle;

use crate::instance;
use crate::utils;
use crate::{events, graphics, session, swapchain, system};

/// Turns a function pointer into the untyped pointer the API hands out.
///
/// `PFN_xrVoidFunction` exists for exactly this. Everything the loader receives has one type, and
/// the loader casts it back to the signature from the specification. The caller is responsible
/// for handing out a pointer with the right signature under the right name.
unsafe fn untyped(pointer: *const ()) -> xr::pfn::VoidFunction {
    unsafe { std::mem::transmute(pointer) }
}

/// Matches a function name against a list of `"xrSomething" => function` pairs.
macro_rules! table {
    ($name:expr, $( $string:literal => $function:path ),* $(,)?) => {
        match $name {
            $( $string => Some(unsafe { untyped($function as *const ()) }), )*
            _ => None,
        }
    };
}

/// The functions an application may call before it has an instance.
///
/// `xrEnumerateApiLayerProperties` belongs here as well. We leave it out until API layers are
/// implemented, since the loader answers it from its own layer list.
fn pre_instance_function(name: &str) -> Option<xr::pfn::VoidFunction> {
    table!(
        name,
        "xrEnumerateInstanceExtensionProperties" => instance::enumerate_instance_extension_properties,
        "xrCreateInstance" => instance::create_instance,
    )
}

/// Everything else needs a live instance. Functions are added here as chapters implement them.
fn instance_function(name: &str) -> Option<xr::pfn::VoidFunction> {
    table!(
        name,
        "xrGetInstanceProcAddr" => get_instance_proc_addr,
        "xrDestroyInstance" => instance::destroy_instance,
        "xrGetInstanceProperties" => instance::get_instance_properties,
        "xrGetSystem" => system::get_system,
        "xrEnumerateViewConfigurations" => system::enumerate_view_configurations,
        "xrGetViewConfigurationProperties" => system::get_view_configuration_properties,
        "xrEnumerateViewConfigurationViews" => system::enumerate_view_configuration_views,
        "xrPollEvent" => events::poll_event,
        "xrCreateSession" => session::create_session,
        "xrDestroySession" => session::destroy_session,
        "xrBeginSession" => session::begin_session,
        "xrEndSession" => session::end_session,
        "xrRequestExitSession" => session::request_exit_session,
        "xrGetOpenGLGraphicsRequirementsKHR" => graphics::get_open_gl_graphics_requirements,
        "xrEnumerateSwapchainFormats" => swapchain::enumerate_swapchain_formats,
        "xrCreateSwapchain" => swapchain::create_swapchain,
        "xrDestroySwapchain" => swapchain::destroy_swapchain,
        "xrEnumerateSwapchainImages" => swapchain::enumerate_swapchain_images,
        "xrAcquireSwapchainImage" => swapchain::acquire_swapchain_image,
        "xrWaitSwapchainImage" => swapchain::wait_swapchain_image,
        "xrReleaseSwapchainImage" => swapchain::release_swapchain_image,
        "xrWaitFrame" => session::wait_frame,
        "xrBeginFrame" => session::begin_frame,
        "xrEndFrame" => session::end_frame,
        "xrResultToString" => result_to_string,
        "xrStructureTypeToString" => structure_type_to_string,
    )
}

pub unsafe extern "system" fn get_instance_proc_addr(
    instance: xr::Instance,
    name: *const c_char,
    function: *mut Option<xr::pfn::VoidFunction>,
) -> xr::Result {
    if name.is_null() || function.is_null() {
        return xr::Result::ERROR_VALIDATION_FAILURE;
    }
    // Start from "nothing found" so a lookup that fails part way through cannot leave a stale
    // pointer behind.
    unsafe { *function = None };

    let name = unsafe { std::ffi::CStr::from_ptr(name) };
    let Ok(name) = name.to_str() else {
        return xr::Result::ERROR_VALIDATION_FAILURE;
    };

    if let Some(found) = pre_instance_function(name) {
        unsafe { *function = Some(found) };
        return xr::Result::SUCCESS;
    }

    // NULL is not in the registry, so one check covers "no instance" and "not our instance".
    if instance == xr::Instance::NULL || !instance::exists(instance) {
        return xr::Result::ERROR_HANDLE_INVALID;
    }

    let Some(found) = instance_function(name) else {
        return xr::Result::ERROR_FUNCTION_UNSUPPORTED;
    };

    unsafe { *function = Some(found) };
    xr::Result::SUCCESS
}

/// Writes the literal name of a result code into `buffer`.
///
/// The application guarantees that `buffer` holds `XR_MAX_RESULT_STRING_SIZE` bytes.
pub unsafe extern "system" fn result_to_string(
    instance: xr::Instance,
    value: xr::Result,
    buffer: *mut c_char,
) -> xr::Result {
    if buffer.is_null() {
        return xr::Result::ERROR_VALIDATION_FAILURE;
    }
    if !instance::exists(instance) {
        return xr::Result::ERROR_HANDLE_INVALID;
    }

    // openxr-sys knows the name of every value in the API and prints the number when it has none.
    let debug = format!("{value:?}");
    let text = if debug.starts_with(|ch: char| ch.is_ascii_digit() || ch == '-') {
        if value.into_raw() >= 0 {
            format!("XR_UNKNOWN_SUCCESS_{debug}")
        } else {
            format!("XR_UNKNOWN_FAILURE_{debug}")
        }
    } else {
        format!("XR_{debug}")
    };

    let buffer = unsafe { std::slice::from_raw_parts_mut(buffer, xr::MAX_RESULT_STRING_SIZE) };
    utils::write_string(buffer, &text);
    xr::Result::SUCCESS
}

/// Writes the literal name of a structure type into `buffer`.
///
/// The application guarantees that `buffer` holds `XR_MAX_STRUCTURE_NAME_SIZE` bytes.
pub unsafe extern "system" fn structure_type_to_string(
    instance: xr::Instance,
    value: xr::StructureType,
    buffer: *mut c_char,
) -> xr::Result {
    if buffer.is_null() {
        return xr::Result::ERROR_VALIDATION_FAILURE;
    }
    if !instance::exists(instance) {
        return xr::Result::ERROR_HANDLE_INVALID;
    }

    let debug = format!("{value:?}");
    let text = if debug.starts_with(|ch: char| ch.is_ascii_digit() || ch == '-') {
        format!("XR_UNKNOWN_STRUCTURE_TYPE_{debug}")
    } else {
        format!("XR_{debug}")
    };

    let buffer = unsafe { std::slice::from_raw_parts_mut(buffer, xr::MAX_STRUCTURE_NAME_SIZE) };
    utils::write_string(buffer, &text);
    xr::Result::SUCCESS
}
