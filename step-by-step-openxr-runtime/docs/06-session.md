# 6. The session

A session is the object an application creates when it starts running XR content on a system. It is created with `xrCreateSession` from a system id, and the rest of the application's XR work hangs off it: swapchains are created from the session, input arrives through it, and its frames are what the runtime composes onto the display. Creating a session also fixes the graphics API the application will render with, which is why `xrCreateSession` expects a graphics binding in its `next` chain. We'll introduce graphics APIs in a future chapter.

A runtime can have several sessions alive at once and decides which one the user sees and which one receives input. A session moves through internal states, and each change is communicated to the application as an event, so it knows when it may render, when its frames are on screen, and when the user can interact with it. The specification calls that sequence the [session lifecycle](https://registry.khronos.org/OpenXR/specs/1.1/html/xrspec.html#session-lifecycle), and most of this chapter is the rules for each state change.

The functions are the five in the [Session](https://registry.khronos.org/OpenXR/specs/1.1/html/xrspec.html#session) chapter: create, destroy, begin, end, and request exit.

## The states

| State          | Who moves the session here                                      |
| -------------- | --------------------------------------------------------------- |
| `IDLE`         | The runtime, right after creation, and after `xrEndSession`     |
| `READY`        | The runtime, when it wants the application to begin             |
| `SYNCHRONIZED` | The runtime, once the frame loop is in step with it             |
| `VISIBLE`      | The runtime, when frames will be shown to the user              |
| `FOCUSED`      | The runtime, when the application may also receive input        |
| `STOPPING`     | The runtime, when it wants the application to stop              |
| `LOSS_PENDING` | The runtime, when the session is being lost and cannot continue |
| `EXITING`      | The runtime, when the application should end its XR experience  |
| `UNKNOWN`      | Nobody. It exists so that zero is not a valid state             |

The application calls `xrBeginSession` when it sees `READY`, `xrEndSession` when it sees `STOPPING`, `xrRequestExitSession` when the user asks to quit, and `xrDestroySession` whenever it is done.

## The session object

Create `src/session.rs`:

```rust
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
```

The registry gives out an `Arc<Session>`, so the fields that change have to sit behind a `Mutex`. There are four of them and they always change together, so one lock covers all four. Everything else about a session is fixed at creation and stays readable without the lock.

`instance` is stored because a session needs two things from its parent: the event queue it reports into, and a way to be found again when the instance is destroyed. `system_id` is stored because `xrBeginSession` has to check the view configuration against the system, and later chapters create swapchains against the same system.

## The cascade

The specification says destroying a parent destroys its children, so `xrDestroyInstance` has to take the instance's sessions with it. That needs a way to remove several entries at once. Add this to `Registry` in `src/utils.rs`, below `remove`:

```rust
    /// Removes every object that matches, for the cascade when a parent is destroyed.
    pub fn remove_if(&self, mut matches: impl FnMut(&T) -> bool) {
        self.objects.lock().unwrap().retain(|_, object| !matches(object));
    }
```

and the function that uses it, next to `get`:

```rust
/// Removes every session that belongs to `instance`.
///
/// The specification says destroying a parent destroys its children, so `xrDestroyInstance` calls
/// this before the instance goes away. Their handles stop working at the same moment.
pub fn destroy_all(instance: xr::Instance) {
    SESSIONS.remove_if(|session| session.instance == instance);
}
```

In `src/instance.rs`, `xrDestroyInstance` gains two lines at the top, above the registry lookup:

```rust
    // Everything the instance owns goes with it, starting with its sessions.
    session::destroy_all(instance);
```

with `session` added to the imports. An application that keeps a session handle past `xrDestroyInstance` now gets `XR_ERROR_HANDLE_INVALID` from every function, which is exactly what the specification promises.

## Reporting a state change

The application never reads the session state directly. There is no `xrGetSessionState` in core OpenXR: states reach the application as `XrEventDataSessionStateChanged`, which this runtime queues. So every change goes through one function:

```rust
/// Moves a session to `state` and queues the event that tells the application about it.
fn transition(session: &Session, handle: xr::Session, state: xr::SessionState) {
    session.state.lock().unwrap().state = state;

    // The queue belongs to the instance, and this is the only reason a session needs to remember
    // which instance created it.
    if let Some(instance_obj) = instance::get(session.instance) {
        events::push(
            &instance_obj.events,
            Event::SessionStateChanged {
                session: handle,
                state,
                time: time::now(),
            },
        );
    }
    log::debug!("session {handle:?} is now {state:?}");
}
```

The state is written before the event is queued, so an application that polls and then calls back in always sees the state it was told about. The timestamp comes from the clock added in the [previous chapter](05-system.md#the-clock), and the queue comes from the instance.

If the instance lookup fails, the event is dropped. That cannot happen through the API, because destroying an instance removes its sessions first, but a function should not panic on a path it does not control.

## Creating a session

```rust
pub unsafe extern "system" fn create_session(
    instance: xr::Instance,
    create_info: *const xr::SessionCreateInfo,
    session: *mut xr::Session,
) -> xr::Result {
    if create_info.is_null() || session.is_null() {
        return xr::Result::ERROR_VALIDATION_FAILURE;
    }
    unsafe { *session = xr::Session::NULL };

    if instance::get(instance).is_none() {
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
    if let Err(error) = system::lookup(instance, create_info.system_id) {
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
    if let Some(entry) = get(handle) {
        transition(&entry, handle, xr::SessionState::IDLE);
        transition(&entry, handle, xr::SessionState::READY);
    }

    log::info!(
        "xrCreateSession: {handle:?} on system {:?}",
        create_info.system_id
    );
    xr::Result::SUCCESS
}
```

`system::lookup` is new. It answers the question "is this a system id this instance reported", and it distinguishes the two failures, because the application can act on them differently:

```rust
/// Looks up the system an id refers to.
///
/// Systems belong to the instance that reported them, so the id alone is not enough. Every
/// function that takes one takes the instance alongside it, and this checks the pair. The two
/// failures are different errors, because an application can tell them apart.
pub fn lookup(instance: xr::Instance, system_id: xr::SystemId) -> Result<System, xr::Result> {
    let Some(instance_obj) = instance::get(instance) else {
        return Err(xr::Result::ERROR_HANDLE_INVALID);
    };

    let found = usize::try_from(system_id.into_raw())
        .ok()
        .and_then(|index| index.checked_sub(1))
        .and_then(|index| instance_obj.systems.get(index));

    match found {
        Some(system) => Ok(system.clone()),
        None => Err(xr::Result::ERROR_SYSTEM_INVALID),
    }
}
```

That goes in `src/system.rs`, below `supported`. `checked_sub` is what rejects `XR_NULL_SYSTEM_ID`, since 0 minus 1 is not a valid index, so a lookup is a subtraction and a bounds check with no map to keep.

!!! Warning "Tech Debt"

    Two pieces of valid usage are skipped in `xrCreateSession`. The `next` chain has to carry exactly one `XrGraphicsBinding*` structure, or the call fails with `XR_ERROR_GRAPHICS_DEVICE_INVALID`. The graphics chapter is where that becomes real. And nothing limits the number of live sessions, though `XR_ERROR_LIMIT_REACHED` exists for runtimes that have to.

!!! Note

    The specification requires the first event for a new session to report `IDLE`, and leaves the runtime to decide when `READY` follows. This runtime has no user to wait for, so it queues both immediately. A runtime with a headset behind it holds `READY` back until the headset is being worn, so applications have to work with either behaviour.

## Destroying a session

```rust
pub unsafe extern "system" fn destroy_session(session: xr::Session) -> xr::Result {
    let Some(destroyed) = SESSIONS.remove(session.into_raw()) else {
        return xr::Result::ERROR_HANDLE_INVALID;
    };
    log::debug!("xrDestroySession: {destroyed:?}");
    xr::Result::SUCCESS
}
```

There is no state check here. The specification allows destroying a session in any state, and expects the application to have stopped using it first. Spaces and swapchains will hang off the session later, and they will be dropped with it.

## Beginning a session

```rust
pub unsafe extern "system" fn begin_session(
    session: xr::Session,
    begin_info: *const xr::SessionBeginInfo,
) -> xr::Result {
    if begin_info.is_null() {
        return xr::Result::ERROR_VALIDATION_FAILURE;
    }
    let Some(entry) = get(session) else {
        return xr::Result::ERROR_HANDLE_INVALID;
    };

    let begin_info = unsafe { &*begin_info };
    if begin_info.ty != xr::SessionBeginInfo::TYPE {
        log::error!("xrBeginSession: unexpected type in XrSessionBeginInfo");
        return xr::Result::ERROR_VALIDATION_FAILURE;
    }

    {
        let mut state = entry.state.lock().unwrap();
        if state.running {
            return xr::Result::ERROR_SESSION_RUNNING;
        }
        // The application may only begin once the runtime has said it is ready.
        if state.state != xr::SessionState::READY {
            return xr::Result::ERROR_SESSION_NOT_READY;
        }
        // A real runtime asks its system here. Until the view configuration chapter, the runtime
        // simply declares what it can render.
        if begin_info.primary_view_configuration_type != xr::ViewConfigurationType::PRIMARY_STEREO {
            log::error!(
                "xrBeginSession: view configuration {:?} is not supported",
                begin_info.primary_view_configuration_type
            );
            return xr::Result::ERROR_VIEW_CONFIGURATION_TYPE_UNSUPPORTED;
        }
        state.running = true;
        state.primary_view_configuration_type = Some(begin_info.primary_view_configuration_type);
    }

    // A real runtime walks these as the application's frames arrive, and only once the user is
    // looking at them. We have no frame loop yet, so the session is focused as soon as it begins.
    transition(&entry, session, xr::SessionState::SYNCHRONIZED);
    transition(&entry, session, xr::SessionState::VISIBLE);
    transition(&entry, session, xr::SessionState::FOCUSED);

    log::info!(
        "xrBeginSession: {session:?} on system {:?} is running",
        entry.system_id
    );
    xr::Result::SUCCESS
}
```

Three things can fail here, and each has its own code:

- **Already running** is `XR_ERROR_SESSION_RUNNING`. The application has a bug.
- **Not in `READY`** is `XR_ERROR_SESSION_NOT_READY`. The application skipped a step, or the user put the headset down.
- **A view configuration the system cannot render** is `XR_ERROR_VIEW_CONFIGURATION_TYPE_UNSUPPORTED`.

The lock is taken in a block of its own so it is released before `transition`, which takes it again. A standard `Mutex` is not reentrant, so holding it across the call would deadlock.

!!! Warning "Tech Debt"

    The three transitions are what a real runtime would do over several frames. They are a placeholder for the frame loop, but the application already sees the sequence of states it will see later, and the test can assert on it.

The specification also says runtime frame state resets when a session begins, so a session that runs, stops and runs again starts from a clean frame state. There is no frame state to reset yet.

## Requesting an exit

```rust
pub unsafe extern "system" fn request_exit_session(session: xr::Session) -> xr::Result {
    let Some(entry) = get(session) else {
        return xr::Result::ERROR_HANDLE_INVALID;
    };

    {
        let mut state = entry.state.lock().unwrap();
        if !state.running {
            return xr::Result::ERROR_SESSION_NOT_RUNNING;
        }
        state.exit_requested = true;
    }

    // The runtime is the only side allowed to decide when the frame loop stops, so it asks the
    // application to stop rather than ending the session itself.
    transition(&entry, session, xr::SessionState::STOPPING);
    xr::Result::SUCCESS
}
```

This call does not end the session. The application has to stop its frame loop and call `xrEndSession` itself, and the runtime cannot take the session out of `STOPPING` until then. That is what lets an application finish the frame it is in, save its state and shut down.

## Ending a session

```rust
pub unsafe extern "system" fn end_session(session: xr::Session) -> xr::Result {
    let Some(entry) = get(session) else {
        return xr::Result::ERROR_HANDLE_INVALID;
    };

    let exit_requested = {
        let mut state = entry.state.lock().unwrap();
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

    transition(&entry, session, xr::SessionState::IDLE);
    if exit_requested {
        // The application asked to leave, and the runtime has nothing left for this session, so
        // it says so explicitly instead of sitting idle.
        transition(&entry, session, xr::SessionState::EXITING);
    }

    log::info!("xrEndSession: {session:?} is no longer running");
    xr::Result::SUCCESS
}
```

A session that is not running cannot be ending, so that check comes first. A running session that is not in `STOPPING` is an application error. The specification is strict here so that the runtime can hand hardware from one application to another without a race.

`XR_ERROR_SESSION_NOT_STOPPING` has a subtlety: the session stops running even when the call fails. The specification is explicit that an error from `xrEndSession` still leaves the application without a running session, so `running` is cleared before the error is returned. An application that ignores the error cannot carry on calling the frame loop functions, and one that retries gets `XR_ERROR_SESSION_NOT_RUNNING` instead.

## The whole path

From creation to destroy, the application sees and produces this:

```
runtime:  session created, IDLE event
runtime:  READY event
app:      xrBeginSession
runtime:  SYNCHRONIZED event
runtime:  VISIBLE event
runtime:  FOCUSED event
app:      xrRequestExitSession when the user wants out
runtime:  STOPPING event
app:      xrEndSession
runtime:  IDLE event
runtime:  EXITING event
app:      xrDestroySession
```

The runtime never ends a session by itself. It asks by moving the session to `STOPPING`, and the application answers with `xrEndSession`.

## Dispatch

The five names join `instance_function` in `src/dispatch.rs`:

```rust
        "xrCreateSession" => session::create_session,
        "xrDestroySession" => session::destroy_session,
        "xrBeginSession" => session::begin_session,
        "xrEndSession" => session::end_session,
        "xrRequestExitSession" => session::request_exit_session,
```

They are instance functions even though none of them takes an instance, because `xrGetInstanceProcAddr` has nothing else to go on. The loader passes the instance it is resolving for, we check it is ours, and each function then checks the session handle it receives. That is also why there is no session table yet.

## Build and test

Replace `test.py`:

```python
import xr

instance = xr.create_instance(xr.InstanceCreateInfo())

system_id = xr.get_system(
    instance, xr.SystemGetInfo(form_factor=xr.FormFactor.HEAD_MOUNTED_DISPLAY)
)
print("system:", system_id.value)

session = xr.create_session(instance, xr.SessionCreateInfo(system_id=system_id))
print("session:", session)


def next_state() -> xr.SessionState:
    """Polls until the session reports a state change, and returns the new state."""
    while True:
        try:
            event = xr.poll_event(instance)
        except xr.EventUnavailable:
            raise RuntimeError("the runtime has nothing more to report")
        if event.type != xr.StructureType.EVENT_DATA_SESSION_STATE_CHANGED:
            print("ignoring event type", event.type)
            continue
        changed = xr.EventDataSessionStateChanged.from_buffer(event)
        state = xr.SessionState(changed.state)
        print(f"state: {state.name} at {changed.time}ns")
        return state


assert next_state() == xr.SessionState.IDLE
assert next_state() == xr.SessionState.READY

xr.begin_session(
    session,
    xr.SessionBeginInfo(
        primary_view_configuration_type=xr.ViewConfigurationType.PRIMARY_STEREO
    ),
)
assert next_state() == xr.SessionState.SYNCHRONIZED
assert next_state() == xr.SessionState.VISIBLE
assert next_state() == xr.SessionState.FOCUSED

xr.request_exit_session(session)
assert next_state() == xr.SessionState.STOPPING

xr.end_session(session)
assert next_state() == xr.SessionState.IDLE
assert next_state() == xr.SessionState.EXITING

xr.destroy_session(session)
xr.destroy_instance(instance)
print("ok")
```

`from_buffer` is how pyopenxr reads an event: the buffer it got back is a `ctypes` structure with room for 4000 bytes, and the event structure is overlaid on top of it. That is the cast `Event::write_into` prepared for.

Build and run:

```bash
cargo build
python test.py
```

You should see the state sequence from the previous section, with timestamps in nanoseconds:

```
system: 1
session: <xr.Session handle at 0x2>
state: IDLE at 1000000000ns
state: READY at 1000002100ns
state: SYNCHRONIZED at 1000125000ns
state: VISIBLE at 1000125500ns
state: FOCUSED at 1000125900ns
state: STOPPING at 1000188200ns
state: IDLE at 1000199900ns
state: EXITING at 1000200300ns
ok
```

The exact numbers move from run to run, and they stay small because the clock starts at the runtime's first use, one second in.

!!! Tip

    Call `xr.begin_session` twice in a row and watch the second one fail with `XR_ERROR_SESSION_RUNNING`. Call `xr.end_session` without `xr.request_exit_session` first and it fails with `XR_ERROR_SESSION_NOT_STOPPING`. The errors are the state machine, so they are the quickest way to see it work.

## Rules that will matter later

- **A session can be lost.** If the runtime can no longer drive the device, the state machine has to move to `LOSS_PENDING`, every function returns `XR_ERROR_SESSION_LOST`, and the application destroys the session and may create another. Nothing can go wrong badly enough yet.
- **`STOPPING` only comes from the runtime.** An application that wants to stop calls `xrRequestExitSession` and waits. This is what lets the runtime fence the frame loop before the hardware changes hands.
- **Most functions are invalid while not running.** `xrWaitFrame` and the rest of the frame loop return `XR_ERROR_SESSION_NOT_RUNNING`. The frame loop chapter adds those checks, and they belong with the functions that need them.
- **A session must be externally synchronized.** The application has to promise not to call two functions on the same session at once, and in particular not to destroy it while another thread is inside a call. Our locks tolerate accidental overlap, but the specification puts the requirement on the application.
- **One instance can own several sessions.** Nothing in the core API forbids it, `XR_EXTX_overlay` depends on it, and `xrCreateSession` has `XR_ERROR_LIMIT_REACHED` for runtimes that cannot. Our runtime allows any number, and their events share the instance's queue, so an application has to read the `session` field of each event. Both sessions can also reach `FOCUSED` here, because there is no input to arbitrate; a runtime with controllers gives focus to one at a time.
- **The state and the queue can disagree for a moment.** A state change is written and then queued, so a second thread calling in between sees the new state before the application has been told about it. Applications are expected to poll on one thread, and to treat events as the source of truth.

## What is still missing

The session begins, runs and ends, but it began against a view configuration that the runtime simply declared. The next chapter makes the runtime answer the question properly, with `xrEnumerateViewConfigurations` and the two functions that describe a configuration's properties and views.
