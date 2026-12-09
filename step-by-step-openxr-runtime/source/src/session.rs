//! Sessions: an application's intention to put XR content in front of the user.
//!
//! A session is created against a system, moves through a fixed set of states, and reports every
//! move to the application as an event. Most of the rules in this file are about which of those
//! moves is allowed to happen when.

use std::sync::{Arc, LazyLock, Mutex};

use openxr_sys as xr;
use xr::Handle;

use crate::events::{self, Event};
use crate::instance;
use crate::system;
use crate::time;
use crate::utils::Registry;

/// The parts of a session that change while the application runs.
#[derive(Debug)]
struct State {
    state: xr::SessionState,
    running: bool,
    exit_requested: bool,
    /// Chosen by the application in `xrBeginSession`, and cleared again by `xrEndSession`.
    primary_view_configuration_type: Option<xr::ViewConfigurationType>,
}

/// Everything the runtime remembers about one session.
#[derive(Debug)]
pub struct Session {
    /// The instance this session belongs to. Destroying the instance destroys the session.
    pub instance: xr::Instance,
    pub system_id: xr::SystemId,
    state: Mutex<State>,
}

static SESSIONS: LazyLock<Registry<Session>> = LazyLock::new(Registry::new);

/// Finds a session we handed out.
pub fn get(session: xr::Session) -> Option<Arc<Session>> {
    SESSIONS.get(session.into_raw())
}

/// Removes every session that belongs to `instance`.
///
/// The specification says destroying a parent destroys its children, so `xrDestroyInstance` calls
/// this before the instance goes away. Their handles stop working at the same moment.
pub fn destroy_all(instance: xr::Instance) {
    SESSIONS.remove_if(|session| session.instance == instance);
}

/// Moves a session to `state` and queues the event that tells the application about it.
///
/// Takes the handle rather than the session object, because the event has to name the handle and
/// the registry maps handles to objects, not the other way round.
fn transition(session: xr::Session, state: xr::SessionState) {
    // A session that is already gone has nothing left to report.
    let Some(session_obj) = get(session) else {
        return;
    };
    session_obj.state.lock().unwrap().state = state;

    // The queue belongs to the instance, and this is the only reason a session needs to remember
    // which instance created it.
    events::push_event(
        session_obj.instance,
        Event::SessionStateChanged {
            session,
            state,
            time: time::now(),
        },
    );
    log::debug!("session {session:?} is now {state:?}");
}

pub unsafe extern "system" fn create_session(
    instance: xr::Instance,
    create_info: *const xr::SessionCreateInfo,
    session: *mut xr::Session,
) -> xr::Result {
    if create_info.is_null() || session.is_null() {
        return xr::Result::ERROR_VALIDATION_FAILURE;
    }
    unsafe { *session = xr::Session::NULL };

    if !instance::exists(instance) {
        return xr::Result::ERROR_HANDLE_INVALID;
    }

    let create_info = unsafe { &*create_info };
    if create_info.ty != xr::SessionCreateInfo::TYPE {
        log::error!("xrCreateSession: unexpected type in XrSessionCreateInfo");
        return xr::Result::ERROR_VALIDATION_FAILURE;
    }
    // No session creation flags are defined, so a non-zero value can only be a mistake.
    if create_info.create_flags.into_raw() != 0 {
        log::error!("xrCreateSession: XrSessionCreateFlags must be 0");
        return xr::Result::ERROR_VALIDATION_FAILURE;
    }

    // The system has to be one this instance reported, not just any number.
    if let Err(error) = system::get(instance, create_info.system_id) {
        log::error!(
            "xrCreateSession: system {:?} was not reported by this instance",
            create_info.system_id
        );
        return error;
    }

    // `next` carries the graphics binding, which says which graphics API the application will
    // render with. We do not read it yet: no graphics extension is enabled, so there is no
    // binding we could accept.

    let handle = xr::Session::from_raw(SESSIONS.insert(Session {
        instance,
        system_id: create_info.system_id,
        state: Mutex::new(State {
            state: xr::SessionState::IDLE,
            running: false,
            exit_requested: false,
            primary_view_configuration_type: None,
        }),
    }));
    unsafe { *session = handle };

    // The first event for a new session is always the move into IDLE. The runtime then decides
    // when it is willing to run, and this one has no user to wait for, so READY follows straight
    // away. On real hardware the second event waits until the headset is actually being worn.
    transition(handle, xr::SessionState::IDLE);
    transition(handle, xr::SessionState::READY);

    log::info!(
        "xrCreateSession: {handle:?} on system {:?}",
        create_info.system_id
    );
    xr::Result::SUCCESS
}

pub unsafe extern "system" fn destroy_session(session: xr::Session) -> xr::Result {
    let Some(destroyed) = SESSIONS.remove(session.into_raw()) else {
        return xr::Result::ERROR_HANDLE_INVALID;
    };
    log::debug!("xrDestroySession: {destroyed:?}");
    xr::Result::SUCCESS
}

pub unsafe extern "system" fn begin_session(
    session: xr::Session,
    begin_info: *const xr::SessionBeginInfo,
) -> xr::Result {
    if begin_info.is_null() {
        return xr::Result::ERROR_VALIDATION_FAILURE;
    }
    let Some(session_obj) = get(session) else {
        return xr::Result::ERROR_HANDLE_INVALID;
    };

    let begin_info = unsafe { &*begin_info };
    if begin_info.ty != xr::SessionBeginInfo::TYPE {
        log::error!("xrBeginSession: unexpected type in XrSessionBeginInfo");
        return xr::Result::ERROR_VALIDATION_FAILURE;
    }

    // The session can only run a view configuration its system knows how to render.
    let Ok(system) = system::get(session_obj.instance, session_obj.system_id) else {
        return xr::Result::ERROR_SYSTEM_INVALID;
    };
    if system
        .view_configuration(begin_info.primary_view_configuration_type)
        .is_none()
    {
        log::error!(
            "xrBeginSession: view configuration {:?} is not supported",
            begin_info.primary_view_configuration_type
        );
        return xr::Result::ERROR_VIEW_CONFIGURATION_TYPE_UNSUPPORTED;
    }

    {
        let mut state = session_obj.state.lock().unwrap();
        if state.running {
            return xr::Result::ERROR_SESSION_RUNNING;
        }
        // The application may only begin once the runtime has said it is ready.
        if state.state != xr::SessionState::READY {
            return xr::Result::ERROR_SESSION_NOT_READY;
        }
        state.running = true;
        state.primary_view_configuration_type = Some(begin_info.primary_view_configuration_type);
    }

    // A real runtime walks these as the application's frames arrive, and only once the user is
    // looking at them. We have no frame loop yet, so the session is focused as soon as it begins.
    transition(session, xr::SessionState::SYNCHRONIZED);
    transition(session, xr::SessionState::VISIBLE);
    transition(session, xr::SessionState::FOCUSED);

    log::info!(
        "xrBeginSession: {session:?} on system {:?} is running",
        session_obj.system_id
    );
    xr::Result::SUCCESS
}

pub unsafe extern "system" fn request_exit_session(session: xr::Session) -> xr::Result {
    let Some(session_obj) = get(session) else {
        return xr::Result::ERROR_HANDLE_INVALID;
    };

    {
        let mut state = session_obj.state.lock().unwrap();
        if !state.running {
            return xr::Result::ERROR_SESSION_NOT_RUNNING;
        }
        state.exit_requested = true;
    }

    // The runtime is the only side allowed to decide when the frame loop stops, so it asks the
    // application to stop rather than ending the session itself.
    transition(session, xr::SessionState::STOPPING);
    xr::Result::SUCCESS
}

pub unsafe extern "system" fn end_session(session: xr::Session) -> xr::Result {
    let Some(session_obj) = get(session) else {
        return xr::Result::ERROR_HANDLE_INVALID;
    };

    let exit_requested = {
        let mut state = session_obj.state.lock().unwrap();
        if !state.running {
            return xr::Result::ERROR_SESSION_NOT_RUNNING;
        }
        // Ending is only allowed once the runtime has asked for the session to stop. The session
        // stops running either way, because the specification says an error from this function
        // still leaves the application without a running session.
        let stopping = state.state == xr::SessionState::STOPPING;
        state.running = false;
        state.primary_view_configuration_type = None;
        if !stopping {
            return xr::Result::ERROR_SESSION_NOT_STOPPING;
        }
        state.exit_requested
    };

    transition(session, xr::SessionState::IDLE);
    if exit_requested {
        // The application asked to leave, and the runtime has nothing left for this session, so
        // it says so explicitly instead of sitting idle.
        transition(session, xr::SessionState::EXITING);
    }

    log::info!("xrEndSession: {session:?} is no longer running");
    xr::Result::SUCCESS
}
