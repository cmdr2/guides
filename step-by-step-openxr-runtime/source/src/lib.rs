//! demo-runtime, an OpenXR runtime written from scratch.
//!
//! The OpenXR loader loads this library, calls `xrNegotiateLoaderRuntimeInterface` and then
//! asks for every other function through our `xrGetInstanceProcAddr`.

mod dispatch;
mod instance;
mod registry;
mod strings;

use std::mem::size_of;
use std::sync::Once;

use openxr_sys as oxr;

/// The version we report for now. Our target is OpenXR 1.1, but we only claim
/// a version once its features exist. Patch versions do not matter for negotiation.
pub const SUPPORTED_API_VERSION: oxr::Version = oxr::Version::new(1, 0, 0);

/// The name and version applications see in `XrInstanceProperties`.
pub const RUNTIME_NAME: &str = "demo-runtime";
pub const RUNTIME_VERSION: oxr::Version = oxr::Version::new(0, 1, 0);

/// The one `xr*` symbol the loader finds by name.
///
/// Every other entry point is handed out through `xrGetInstanceProcAddr`, which keeps our symbols
/// from clashing with the loader's.
///
/// # Safety
///
/// The loader passes two pointers into structures it owns. They must be readable, correctly
/// aligned and describe the layout the caller claims in their `struct_type` and `struct_size`.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn xrNegotiateLoaderRuntimeInterface(
    loader_info: *const oxr::NegotiateLoaderInfo,
    runtime_request: *mut oxr::NegotiateRuntimeRequest,
) -> oxr::Result {
    init_logging();

    if loader_info.is_null() || runtime_request.is_null() {
        return oxr::Result::ERROR_VALIDATION_FAILURE;
    }
    let loader_info = unsafe { &*loader_info };
    let runtime_request = unsafe { &mut *runtime_request };

    // The loader and the runtime share a private struct layout. The loader fills in the fields
    // that describe the layout it uses, so we can refuse to read garbage if it does not match.
    let layout_mismatch = loader_info.struct_type != oxr::LoaderInterfaceStructs::LOADER_INFO
        || loader_info.struct_version as usize != oxr::LOADER_INFO_STRUCT_VERSION
        || loader_info.struct_size != size_of::<oxr::NegotiateLoaderInfo>()
        || runtime_request.struct_type != oxr::LoaderInterfaceStructs::RUNTIME_REQUEST
        || runtime_request.struct_version as usize != oxr::RUNTIME_INFO_STRUCT_VERSION
        || runtime_request.struct_size != size_of::<oxr::NegotiateRuntimeRequest>();
    if layout_mismatch {
        log::error!("loader passed negotiation structures we do not understand");
        return oxr::Result::ERROR_INITIALIZATION_FAILED;
    }

    // Loader and runtime have to agree on the interface version and on the API version.
    let interface_version = oxr::CURRENT_LOADER_RUNTIME_VERSION as u32;
    if !(loader_info.min_interface_version..=loader_info.max_interface_version).contains(&interface_version)
    {
        log::error!(
            "loader wants interface version {}-{}, we only speak {interface_version}",
            loader_info.min_interface_version,
            loader_info.max_interface_version
        );
        return oxr::Result::ERROR_INITIALIZATION_FAILED;
    }

    if !api_version_in_range(
        loader_info.min_api_version,
        loader_info.max_api_version,
        SUPPORTED_API_VERSION,
    ) {
        log::error!(
            "loader supports OpenXR {}-{}, we implement {SUPPORTED_API_VERSION}",
            loader_info.min_api_version,
            loader_info.max_api_version
        );
        return oxr::Result::ERROR_INITIALIZATION_FAILED;
    }

    runtime_request.runtime_interface_version = interface_version;
    runtime_request.runtime_api_version = SUPPORTED_API_VERSION;
    runtime_request.get_instance_proc_addr = Some(dispatch::get_instance_proc_addr);

    log::info!("negotiated with the loader, OpenXR {SUPPORTED_API_VERSION}");
    oxr::Result::SUCCESS
}

/// Checks `candidate` against an inclusive version range, ignoring patch versions.
fn api_version_in_range(min: oxr::Version, max: oxr::Version, candidate: oxr::Version) -> bool {
    let (min, max, candidate) = (
        (min.major(), min.minor()),
        (max.major(), max.minor()),
        (candidate.major(), candidate.minor()),
    );
    min <= candidate && candidate <= max
}

static LOGGER: Once = Once::new();

/// Sets up logging the first time the loader talks to us.
fn init_logging() {
    LOGGER.call_once(|| {
        env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info"))
            .format_timestamp_millis()
            .init();
    });
}
