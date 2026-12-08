//! The event queue behind `xrPollEvent`.
//!
//! OpenXR tells the application about almost everything that happens asynchronously through
//! events, and the application asks for one event at a time. The runtime keeps the ones it has
//! produced in a queue until the application comes back for them.

use std::collections::VecDeque;
use std::sync::Mutex;

use openxr_sys as xr;

use crate::instance;

/// Something the runtime has to tell the application about.
///
/// Every variant ends up as one of the `XrEventData*` structures. The queue needs a type before
/// it can hold anything, so the first event is defined here, and the chapter after this one is
/// what starts sending it.
#[derive(Debug)]
pub enum Event {
    /// A session moved from one state to another.
    SessionStateChanged {
        session: xr::Session,
        state: xr::SessionState,
        time: xr::Time,
    },
}

impl Event {
    /// Copies the event into the buffer the application handed to `xrPollEvent`.
    fn write_into(self, buffer: &mut xr::EventDataBuffer) {
        match self {
            Event::SessionStateChanged {
                session,
                state,
                time,
            } => {
                // The specification allows a pointer to the buffer to be cast to any event
                // structure whose type matches. Every event structure begins with `type` and
                // `next`, and its remaining fields start where `varying` starts, so writing the
                // structure over the buffer keeps the fields in step with the header instead of
                // hardcoding offsets here.
                let event = xr::EventDataSessionStateChanged {
                    ty: xr::EventDataSessionStateChanged::TYPE,
                    next: std::ptr::null(),
                    session,
                    state,
                    time,
                };
                unsafe {
                    std::ptr::from_mut(buffer)
                        .cast::<xr::EventDataSessionStateChanged>()
                        .write(event);
                }
            }
        }
    }
}

/// The events waiting for the application, oldest first.
pub type Queue = Mutex<VecDeque<Event>>;

/// Adds an event to the back of the queue.
pub fn push(queue: &Queue, event: Event) {
    queue.lock().unwrap().push_back(event);
}

pub unsafe extern "system" fn poll_event(
    instance: xr::Instance,
    event_data: *mut xr::EventDataBuffer,
) -> xr::Result {
    if event_data.is_null() {
        return xr::Result::ERROR_VALIDATION_FAILURE;
    }
    let Some(instance_obj) = instance::get(instance) else {
        return xr::Result::ERROR_HANDLE_INVALID;
    };

    let event_data = unsafe { &mut *event_data };
    // The application has to announce the buffer it passes, so a wrong type is caught before
    // anything is written into it.
    if event_data.ty != xr::EventDataBuffer::TYPE {
        log::error!("xrPollEvent: unexpected type in XrEventDataBuffer");
        return xr::Result::ERROR_VALIDATION_FAILURE;
    }

    let Some(event) = instance_obj.events.lock().unwrap().pop_front() else {
        // Not a failure. The application is meant to keep polling, so the specification makes
        // this a success code and lets the application tell the two apart by value.
        return xr::Result::EVENT_UNAVAILABLE;
    };

    event.write_into(event_data);
    log::debug!("xrPollEvent: {:?}", event_data.ty);
    xr::Result::SUCCESS
}
