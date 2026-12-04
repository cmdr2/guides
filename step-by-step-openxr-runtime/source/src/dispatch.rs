//! `xrGetInstanceProcAddr` and the table of entry points behind it.
//!
//! The loader never links against our functions directly. It asks for them by name, and it only
//! asks for names the application is allowed to call: core functions, plus functions that belong
//! to extensions the application enabled when it created its instance.

use std::ffi::c_char;

use openxr_sys as oxr;
use oxr::Handle;

use crate::instance;

/// Turns a function pointer into the untyped pointer the API hands out.
///
/// `PFN_xrVoidFunction` exists for exactly this. Everything the loader receives has one type, and
/// the loader casts it back to the signature from the specification. The caller is responsible
/// for handing out a pointer with the right signature under the right name.
unsafe fn untyped(pointer: *const ()) -> oxr::pfn::VoidFunction {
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

/// The three functions an application may call before it has an instance.
fn pre_instance_function(name: &str) -> Option<oxr::pfn::VoidFunction> {
    table!(
        name,
        "xrEnumerateApiLayerProperties" => instance::enumerate_api_layer_properties,
        "xrEnumerateInstanceExtensionProperties" => instance::enumerate_instance_extension_properties,
        "xrCreateInstance" => instance::create_instance,
    )
}

/// Everything else needs a live instance. Functions are added here as chapters implement them.
fn instance_function(name: &str) -> Option<oxr::pfn::VoidFunction> {
    table!(
        name,
        "xrGetInstanceProcAddr" => get_instance_proc_addr,
        "xrDestroyInstance" => instance::destroy_instance,
        "xrGetInstanceProperties" => instance::get_instance_properties,
        "xrResultToString" => instance::result_to_string,
        "xrStructureTypeToString" => instance::structure_type_to_string,
    )
}

pub unsafe extern "system" fn get_instance_proc_addr(
    instance: oxr::Instance,
    name: *const c_char,
    function: *mut Option<oxr::pfn::VoidFunction>,
) -> oxr::Result {
    if name.is_null() || function.is_null() {
        return oxr::Result::ERROR_VALIDATION_FAILURE;
    }
    // Start from "nothing found" so a lookup that fails part way through cannot leave a stale
    // pointer behind.
    unsafe { *function = None };

    let name = unsafe { std::ffi::CStr::from_ptr(name) };
    let Ok(name) = name.to_str() else {
        return oxr::Result::ERROR_VALIDATION_FAILURE;
    };

    if let Some(found) = pre_instance_function(name) {
        unsafe { *function = Some(found) };
        return oxr::Result::SUCCESS;
    }

    if instance == oxr::Instance::NULL {
        return oxr::Result::ERROR_HANDLE_INVALID;
    }
    if !instance::exists(instance) {
        return oxr::Result::ERROR_HANDLE_INVALID;
    }

    match instance_function(name) {
        Some(found) => {
            unsafe { *function = Some(found) };
            oxr::Result::SUCCESS
        }
        None => oxr::Result::ERROR_FUNCTION_UNSUPPORTED,
    }
}
