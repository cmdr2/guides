//! Sessions: an application's intention to put XR content in front of the user.
//!
//! A session is created against a system, moves through a fixed set of states, and reports every
//! move to the application as an event. Most of the rules in this file are about which of those
//! moves is allowed to happen when.

use std::sync::{Arc, Condvar, LazyLock, Mutex};

use openxr_sys as xr;
use xr::Handle;

use crate::events::{self, Event};
use crate::graphics::{self, Graphics};
use crate::instance;
use crate::swapchain;
use crate::system;
use crate::utils::{self, Registry};

/// The parts of a session that change while the application runs.
#[derive(Debug)]
struct State {
    state: xr::SessionState,
    exit_requested: bool,
    /// Chosen by the application in `xrBeginSession`, and cleared again by `xrEndSession`.
    primary_view_configuration_type: Option<xr::ViewConfigurationType>,
    /// The predicted display time from the last `xrWaitFrame`.
    predicted_display_time: xr::Time,
    /// A prediction was handed out and `xrBeginFrame` has not claimed it yet.
    prediction_unclaimed: bool,
    /// True between `xrBeginFrame` and `xrEndFrame`.
    frame_in_progress: bool,
}

impl State {
    /// A session runs from `xrBeginSession` until `xrEndSession`.
    fn running(&self) -> bool {
        matches!(
            self.state,
            xr::SessionState::SYNCHRONIZED
                | xr::SessionState::VISIBLE
                | xr::SessionState::FOCUSED
                | xr::SessionState::STOPPING
                | xr::SessionState::LOSS_PENDING
        )
    }

    /// Clears the frame functions when a session starts or stops.
    fn reset_frame(&mut self) {
        self.predicted_display_time = xr::Time::from_nanos(0);
        self.prediction_unclaimed = false;
        self.frame_in_progress = false;
    }
}

/// Everything the runtime remembers about one session.
#[derive(Debug)]
pub struct Session {
    /// The instance this session belongs to. Destroying the instance destroys the session.
    pub instance: xr::Instance,
    pub system_id: xr::SystemId,
    /// The API the application renders with, read from the binding it passed in.
    pub graphics: Graphics,
    state: Mutex<State>,
    /// Wakes `xrWaitFrame` when the frame it waits for is begun, or when the session stops.
    frame_begun: Condvar,
}

/// The refresh rate the runtime drives, in nanoseconds.
///
/// A real runtime reads this from the panel. 90 Hz is a common headset rate, and the frame loop
/// throttles the application to it.
fn display_period() -> xr::Duration {
    xr::Duration::from_nanos(11_111_111)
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
            time: utils::time_now(),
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
    // render with. Every image the runtime hands out afterwards is in that API's terms, so this
    // is decided once, here, and kept on the session.
    let graphics = graphics::detect(create_info.next);

    let handle = xr::Session::from_raw(SESSIONS.insert(Session {
        instance,
        system_id: create_info.system_id,
        graphics,
        state: Mutex::new(State {
            state: xr::SessionState::IDLE,
            exit_requested: false,
            primary_view_configuration_type: None,
            predicted_display_time: xr::Time::from_nanos(0),
            prediction_unclaimed: false,
            frame_in_progress: false,
        }),
        frame_begun: Condvar::new(),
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
    // The images go with the session that owns them, and so do their textures.
    swapchain::destroy_all(session);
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
        if state.running() {
            return xr::Result::ERROR_SESSION_RUNNING;
        }
        // The application may only begin once the runtime has said it is ready.
        if state.state != xr::SessionState::READY {
            return xr::Result::ERROR_SESSION_NOT_READY;
        }
        state.primary_view_configuration_type = Some(begin_info.primary_view_configuration_type);
        // Beginning a session resets the frame functions as well: an application that was in the
        // middle of a frame when it ended the last session starts the new one from the top.
        state.reset_frame();
    }

    // A real runtime walks these as the application's frames arrive, and only once the user is
    // looking at them. There is no user here, so the session is focused as soon as it begins.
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
        if !state.running() {
            return xr::Result::ERROR_SESSION_NOT_RUNNING;
        }
        state.exit_requested = true;
    }

    // The runtime is the only side allowed to decide when the frame loop stops, so it asks the
    // application to stop rather than ending the session itself.
    transition(session, xr::SessionState::STOPPING);
    // A thread blocked in `xrWaitFrame` has to find out that the session is stopping.
    session_obj.frame_begun.notify_all();
    xr::Result::SUCCESS
}

pub unsafe extern "system" fn end_session(session: xr::Session) -> xr::Result {
    let Some(session_obj) = get(session) else {
        return xr::Result::ERROR_HANDLE_INVALID;
    };

    let (exit_requested, not_stopping) = {
        let mut state = session_obj.state.lock().unwrap();
        if !state.running() {
            return xr::Result::ERROR_SESSION_NOT_RUNNING;
        }
        state.primary_view_configuration_type = None;
        state.reset_frame();
        // A thread blocked in `xrWaitFrame` has to find out that the session is no longer running.
        session_obj.frame_begun.notify_all();
        (
            state.exit_requested,
            state.state != xr::SessionState::STOPPING,
        )
    };

    // `xrEndSession` always leaves the session not running and moves it to IDLE, even when it
    // fails because the session was not in STOPPING.
    transition(session, xr::SessionState::IDLE);
    if not_stopping {
        log::warn!("xrEndSession: the session was not STOPPING");
        return xr::Result::ERROR_SESSION_NOT_STOPPING;
    }
    if exit_requested {
        // The application asked to leave, and the runtime has nothing left for this session, so
        // it says so explicitly instead of sitting idle.
        transition(session, xr::SessionState::EXITING);
    }

    log::info!("xrEndSession: {session:?} is no longer running");
    xr::Result::SUCCESS
}

pub unsafe extern "system" fn wait_frame(
    session: xr::Session,
    wait_info: *const xr::FrameWaitInfo,
    frame_state: *mut xr::FrameState,
) -> xr::Result {
    if frame_state.is_null() {
        return xr::Result::ERROR_VALIDATION_FAILURE;
    }

    if !wait_info.is_null() {
        let wait_info = unsafe { &*wait_info };
        if wait_info.ty != xr::FrameWaitInfo::TYPE {
            log::error!("xrWaitFrame: unexpected type in XrFrameWaitInfo");
            return xr::Result::ERROR_VALIDATION_FAILURE;
        }
    }

    let Some(session_obj) = get(session) else {
        return xr::Result::ERROR_HANDLE_INVALID;
    };

    let mut state = session_obj.state.lock().unwrap();
    if !state.running() {
        return xr::Result::ERROR_SESSION_NOT_RUNNING;
    }

    // One `xrBeginFrame` belongs to each `xrWaitFrame`, so this call waits until the frame it
    // handed out last time has been begun. A stopping session is never going to begin it, so
    // the wait lets go and the application can see the STOPPING event.
    if state.prediction_unclaimed && state.state != xr::SessionState::STOPPING {
        log::warn!("xrWaitFrame: blocking until the last frame is begun");
    }
    while state.prediction_unclaimed && state.state != xr::SessionState::STOPPING {
        state = session_obj.frame_begun.wait(state).unwrap();
        if !state.running() {
            return xr::Result::ERROR_SESSION_NOT_RUNNING;
        }
    }

    // pace the frames. current shortcuts:
    // - using a naive 1/3rd-of-period algorithm
    // - using the runtime's epoch as the start of the display periods, instead of the actual
    //   vsync times from the hardware
    let period = display_period().as_nanos();
    let app_render_time = period / 3; // assumption
    let now = utils::time_now().as_nanos();
    let predicted_nanos = (now + app_render_time).div_euclid(period) * period + period;
    let predicted_nanos = predicted_nanos.max(state.predicted_display_time.as_nanos() + period);
    let wake = predicted_nanos - app_render_time;

    let sleep = wake - now;
    // release the lock before sleeping
    drop(state);
    if sleep > 0 {
        std::thread::sleep(std::time::Duration::from_nanos(sleep as u64));
    }

    let mut state = session_obj.state.lock().unwrap();
    if !state.running() {
        return xr::Result::ERROR_SESSION_NOT_RUNNING;
    }

    state.predicted_display_time = xr::Time::from_nanos(predicted_nanos);
    state.prediction_unclaimed = true;

    let frame_state = unsafe { &mut *frame_state };
    frame_state.ty = xr::FrameState::TYPE;
    frame_state.next = std::ptr::null_mut();
    frame_state.predicted_display_time = state.predicted_display_time;
    frame_state.predicted_display_period = xr::Duration::from_nanos(period);
    // A stopping session is about to end, so there is nothing left to render for.
    frame_state.should_render = if state.state == xr::SessionState::STOPPING {
        xr::FALSE
    } else {
        xr::TRUE
    };

    log::debug!("xrWaitFrame: display time {}", predicted_nanos);
    xr::Result::SUCCESS
}

pub unsafe extern "system" fn begin_frame(
    session: xr::Session,
    begin_info: *const xr::FrameBeginInfo,
) -> xr::Result {
    if !begin_info.is_null() {
        let begin_info = unsafe { &*begin_info };
        if begin_info.ty != xr::FrameBeginInfo::TYPE {
            log::error!("xrBeginFrame: unexpected type in XrFrameBeginInfo");
            return xr::Result::ERROR_VALIDATION_FAILURE;
        }
    }

    let Some(session_obj) = get(session) else {
        return xr::Result::ERROR_HANDLE_INVALID;
    };

    let mut state = session_obj.state.lock().unwrap();
    if !state.running() {
        return xr::Result::ERROR_SESSION_NOT_RUNNING;
    }

    if state.frame_in_progress && state.prediction_unclaimed {
        // wait;begin;wait;begin
        log::warn!("xrBeginFrame: discarded the frame that was in progress");
        state.prediction_unclaimed = false;
        session_obj.frame_begun.notify_all();
        return xr::Result::FRAME_DISCARDED;
    }

    if state.frame_in_progress || !state.prediction_unclaimed {
        // wait;begin;begin; OR begin; (without a wait)
        return xr::Result::ERROR_CALL_ORDER_INVALID;
    }

    state.prediction_unclaimed = false;
    state.frame_in_progress = true;
    // The frame for this prediction is being drawn, so `xrWaitFrame` may hand out the next one.
    session_obj.frame_begun.notify_all();
    xr::Result::SUCCESS
}

pub unsafe extern "system" fn end_frame(
    session: xr::Session,
    end_info: *const xr::FrameEndInfo,
) -> xr::Result {
    if end_info.is_null() {
        return xr::Result::ERROR_VALIDATION_FAILURE;
    }
    let Some(session_obj) = get(session) else {
        return xr::Result::ERROR_HANDLE_INVALID;
    };

    let end_info = unsafe { &*end_info };
    if end_info.ty != xr::FrameEndInfo::TYPE {
        log::error!("xrEndFrame: unexpected type in XrFrameEndInfo");
        return xr::Result::ERROR_VALIDATION_FAILURE;
    }

    let mut state = session_obj.state.lock().unwrap();
    if !state.running() {
        return xr::Result::ERROR_SESSION_NOT_RUNNING;
    }
    // Every end needs a begin before it, and clearing the flag is what marks the frame as
    // finished.
    if !state.frame_in_progress {
        return xr::Result::ERROR_CALL_ORDER_INVALID;
    }
    state.frame_in_progress = false;

    // The panel shows the world. There is no camera to blend a picture of the room with.
    if end_info.environment_blend_mode != xr::EnvironmentBlendMode::OPAQUE {
        log::error!(
            "xrEndFrame: blend mode {:?} is not supported",
            end_info.environment_blend_mode
        );
        return xr::Result::ERROR_ENVIRONMENT_BLEND_MODE_UNSUPPORTED;
    }
    // No layer type is implemented yet, so a frame can only be empty. An empty frame clears the
    // display, and there is nothing here yet that could clear it, so the frame is dropped.
    if end_info.layer_count != 0 {
        log::error!("xrEndFrame: composition layers are not implemented yet");
        return xr::Result::ERROR_LAYER_INVALID;
    }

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
}
