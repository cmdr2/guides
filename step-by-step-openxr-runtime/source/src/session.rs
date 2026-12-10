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
    running: bool,
    exit_requested: bool,
    /// Chosen by the application in `xrBeginSession`, and cleared again by `xrEndSession`.
    primary_view_configuration_type: Option<xr::ViewConfigurationType>,
    frame: Frame,
}

/// The state of the frame functions.
///
/// `xrWaitFrame` tells the application when its next frame will be shown and whether to draw it.
/// `xrBeginFrame` starts the frame. `xrEndFrame` submits the frame for composition. A new
/// prediction can be handed out before the frame in progress ends, so the two stages are tracked
/// separately.
#[derive(Debug)]
struct Frame {
    /// The predicted display time from the last `xrWaitFrame`.
    predicted_display_time: xr::Time,
    /// A prediction was handed out and `xrBeginFrame` has not claimed it yet.
    prediction_unclaimed: bool,
    /// True between `xrBeginFrame` and `xrEndFrame`.
    in_progress: bool,
}

impl Frame {
    /// The state a session is in when it starts running: nothing handed out, no frame in progress.
    fn new() -> Self {
        Self {
            predicted_display_time: xr::Time::from_nanos(0),
            prediction_unclaimed: false,
            in_progress: false,
        }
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
    /// Wakes `xrWaitFrame` when the frame it is waiting on has been begun.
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
            running: false,
            exit_requested: false,
            primary_view_configuration_type: None,
            frame: Frame::new(),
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
        if state.running {
            return xr::Result::ERROR_SESSION_RUNNING;
        }
        // The application may only begin once the runtime has said it is ready.
        if state.state != xr::SessionState::READY {
            return xr::Result::ERROR_SESSION_NOT_READY;
        }
        state.running = true;
        state.primary_view_configuration_type = Some(begin_info.primary_view_configuration_type);
        // Beginning a session resets the frame functions as well: an application that was in the
        // middle of a frame when it ended the last session starts the new one from the top.
        state.frame = Frame::new();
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
        if !state.running {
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

    let exit_requested = {
        let mut state = session_obj.state.lock().unwrap();
        if !state.running {
            return xr::Result::ERROR_SESSION_NOT_RUNNING;
        }
        // Ending is only allowed once the runtime has asked for the session to stop. The session
        // stops running either way, because the specification says an error from this function
        // still leaves the application without a running session.
        state.running = false;
        state.primary_view_configuration_type = None;
        state.frame = Frame::new();
        // A thread blocked in `xrWaitFrame` has to find out that the session is no longer running.
        session_obj.frame_begun.notify_all();
        if state.state != xr::SessionState::STOPPING {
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

pub unsafe extern "system" fn wait_frame(
    session: xr::Session,
    wait_info: *const xr::FrameWaitInfo,
    frame_state: *mut xr::FrameState,
) -> xr::Result {
    if frame_state.is_null() {
        return xr::Result::ERROR_VALIDATION_FAILURE;
    }
    // `frameState` is an output parameter, so all of it is written, not just the fields we have
    // an opinion about. An application that reads it after an error sees zeros.
    let frame_state_out = unsafe { &mut *frame_state };
    *frame_state_out = xr::FrameState {
        ty: xr::FrameState::TYPE,
        next: std::ptr::null_mut(),
        predicted_display_time: xr::Time::from_nanos(0),
        predicted_display_period: display_period(),
        should_render: xr::FALSE,
    };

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
    if !state.running {
        return xr::Result::ERROR_SESSION_NOT_RUNNING;
    }

    // One `xrBeginFrame` belongs to each `xrWaitFrame`, so this call waits until the frame it
    // handed out last time has been begun. A stopping session is never going to begin it, so
    // the wait lets go and the application can see the STOPPING event.
    if state.frame.prediction_unclaimed && state.state != xr::SessionState::STOPPING {
        log::warn!("xrWaitFrame: blocking until the last display time is begun");
    }
    while state.frame.prediction_unclaimed && state.state != xr::SessionState::STOPPING {
        state = session_obj.frame_begun.wait(state).unwrap();
        if !state.running {
            return xr::Result::ERROR_SESSION_NOT_RUNNING;
        }
    }

    // Throttling happens here and nowhere else. The display time is the next point on our fixed
    // grid, which starts when the runtime does, not when the display's vsync does. The
    // application is woken a third of a period before it, so it has time to render. That lead is
    // a guess, not a measurement.
    let period = display_period().as_nanos();
    let lead = period / 3;
    let now = utils::time_now().as_nanos();
    let predicted_nanos = (state.frame.predicted_display_time.as_nanos() + period)
        .max((now + lead).div_euclid(period) * period + period);
    let wake = predicted_nanos - lead;

    let sleep = wake - now;
    // Not while holding the lock, no matter how short the sleep is: the guard is shared with the
    // functions the application calls from its render thread.
    drop(state);
    if sleep > 0 {
        std::thread::sleep(std::time::Duration::from_nanos(sleep as u64));
    }

    let mut state = session_obj.state.lock().unwrap();
    if !state.running {
        return xr::Result::ERROR_SESSION_NOT_RUNNING;
    }

    let predicted = xr::Time::from_nanos(predicted_nanos);
    state.frame.predicted_display_time = predicted;
    state.frame.prediction_unclaimed = true;

    *frame_state_out = xr::FrameState {
        ty: xr::FrameState::TYPE,
        next: std::ptr::null_mut(),
        predicted_display_time: predicted,
        predicted_display_period: display_period(),
        // A stopping session is about to end, so there is nothing left to render for.
        should_render: if state.state == xr::SessionState::STOPPING {
            xr::FALSE
        } else {
            xr::TRUE
        },
    };

    log::debug!("xrWaitFrame: display time {}", predicted.as_nanos());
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
    if !state.running {
        return xr::Result::ERROR_SESSION_NOT_RUNNING;
    }

    // A begin while a frame is already in progress discards that frame. If the application
    // waited for a new prediction, this begin refers to it; otherwise the frame in progress is
    // left alone so the application can still end it.
    if state.frame.in_progress {
        log::warn!("xrBeginFrame: discarded the frame that was in progress");
        state.frame.prediction_unclaimed = false;
        session_obj.frame_begun.notify_all();
        return xr::Result::FRAME_DISCARDED;
    }

    // Without a frame in progress, begin needs a prediction that no other begin has claimed.
    if !state.frame.prediction_unclaimed {
        return xr::Result::ERROR_CALL_ORDER_INVALID;
    }

    state.frame.prediction_unclaimed = false;
    state.frame.in_progress = true;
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
    if !state.running {
        return xr::Result::ERROR_SESSION_NOT_RUNNING;
    }
    // Every end needs a begin before it, and clearing the flag is what marks the frame as
    // finished.
    if !state.frame.in_progress {
        // The application ended a frame it never began, so the prediction it is still holding
        // goes with it. Keeping it would make the next `xrWaitFrame` wait for a begin that is
        // never coming.
        state.frame.prediction_unclaimed = false;
        return xr::Result::ERROR_CALL_ORDER_INVALID;
    }
    state.frame.in_progress = false;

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
