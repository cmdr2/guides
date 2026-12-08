# 5. The system and the event queue

A system is a set of XR devices the runtime can drive together: a display, the tracking that goes with it, and whatever input it can take. The application does not create one, and it cannot destroy one. It asks the instance for a system with the form factor it wants, and gets an `XrSystemId` back. That id is what ties the sessions it creates to the hardware behind them.

The instance from the last chapter is a real object, but it does not stand for any hardware yet. This chapter adds `xrGetSystem`, which is how an application picks a system. It also adds `xrPollEvent` and the queue behind it, because a session reports every state change through events. Those events carry a time, so the clock they are stamped with arrives here as well. The first event is pushed in the [session chapter](06-session.md).

## Atoms and handles

`XrSystemId` is a 64-bit number like a handle, but it is an _atom_, and the two behave differently:

- A handle refers to an object the runtime created for the application. Destroying the object makes the handle invalid, and the registry from [chapter 3](03-scaffolding-2.md) can tell a live handle from a stale one.
- An atom names something the runtime already knows about, such as a system or a path. There is nothing to create and nothing to destroy, so no registry sits behind it.

An atom also means less outside the instance that returned it. Section 5.2 of the [specification](https://registry.khronos.org/OpenXR/specs/1.1/html/xrspec.html#system-getting) says the only `XrSystemId` that stands for the same thing in every instance is `XR_NULL_SYSTEM_ID`, which is 0 and is never a system. `XrPath` carries the same rule in words: a path from one instance must not be used with another ([section 6.1](https://registry.khronos.org/OpenXR/specs/1.1/html/xrspec.html#semantic-paths-path-atom-type)).

So systems are stored on the instance, not in a process-wide table.

## The system table

Create `src/system.rs`:

```rust
//! A system is a set of devices the runtime can drive together. An application picks one by form
//! factor and gets an `XrSystemId` back, which it then hands to `xrCreateSession`.

use openxr_sys as xr;

use crate::instance;

#[derive(Clone, Debug)]
pub struct System {
    pub form_factor: xr::FormFactor,
}

pub fn supported() -> Vec<System> {
    vec![System {
        form_factor: xr::FormFactor::HEAD_MOUNTED_DISPLAY,
    }]
}
```

There are two form factors in core OpenXR: `HEAD_MOUNTED_DISPLAY` and `HANDHELD_DISPLAY`. The second is for a phone held in the hand, where the user can touch the screen and a camera shows them the world. For now we only support `HEAD_MOUNTED_DISPLAY`.

## Creating the system id

The id of a system is its position in the list plus one, since 0 is reserved for `XR_NULL_SYSTEM_ID`. The system is not an object anyone creates, so `xrGetSystem` only has to find the matching entry and return its id. Add this below `supported`:

```rust
pub unsafe extern "system" fn get_system(
    instance: xr::Instance,
    get_info: *const xr::SystemGetInfo,
    system_id: *mut xr::SystemId,
) -> xr::Result {
    if get_info.is_null() || system_id.is_null() {
        return xr::Result::ERROR_VALIDATION_FAILURE;
    }
    unsafe { *system_id = xr::SystemId::NULL };

    // `instance::get` will be implemented later in this chapter.
    let Some(instance_obj) = instance::get(instance) else {
        return xr::Result::ERROR_HANDLE_INVALID;
    };

    let get_info = unsafe { &*get_info };
    if get_info.ty != xr::SystemGetInfo::TYPE {
        log::error!("xrGetSystem: unexpected type in XrSystemGetInfo");
        return xr::Result::ERROR_VALIDATION_FAILURE;
    }

    // The form factor is the whole request. Answering from a fixed list means the same form
    // factor gets the same id every time.
    // `systems` will be implemented later in this chapter.
    let found = instance_obj
        .systems
        .iter()
        .position(|system| system.form_factor == get_info.form_factor);
    let Some(index) = found else {
        log::error!(
            "xrGetSystem: form factor {:?} is not supported",
            get_info.form_factor
        );
        return xr::Result::ERROR_FORM_FACTOR_UNSUPPORTED;
    };

    let id = xr::SystemId::from_raw(index as u64 + 1);
    unsafe { *system_id = id };
    log::debug!("xrGetSystem: {:?} is system {id:?}", get_info.form_factor);
    xr::Result::SUCCESS
}
```

!!! Warning "Tech Debt"

    The specification says a form factor that exists but is temporarily unavailable has to return `XR_ERROR_FORM_FACTOR_UNAVAILABLE`, for example when the headset is not plugged in. We'll address this in a later chapter, when we'll talk to real hardware.

!!! Note

    `XrSystemGetInfo::next` has no structures defined for it, so there is nothing to walk and we do not read it. The graphics extensions arrive later and put their structures in `XrSessionCreateInfo::next`, not here.

## The clock

Events report when something happened, so the runtime needs a clock before it can send one.

`XrTime` is nanoseconds, signed, and monotonic. The specification leaves the epoch to the runtime, but it fixes two things about the values. Every time the runtime reports comes from the same clock, and zero or a negative time is not a valid `XrTime`. It also asks for an epoch far enough in the past that an application looking back for an earlier pose does not run out of history. We set "zero" as one second before the runtime first asks for the time.

Create `src/time.rs`:

```rust
//! The clock behind `XrTime`.
//!
//! `XrTime` counts nanoseconds and never goes backwards. The point it counts from is ours to
//! choose, as long as every time the runtime hands out comes from the same clock. Zero and
//! negative times are not valid, and applications look a little way into the past for poses, so
//! the clock starts one second in rather than at zero.

use std::sync::LazyLock;
use std::time::Instant;

use openxr_sys as xr;

/// One second, in the nanoseconds `XrTime` counts.
///
/// This is the first value the clock reports, which leaves a second of history for anything that
/// looks back in time.
const START: i64 = 1_000_000_000;

static EPOCH: LazyLock<Instant> = LazyLock::new(Instant::now);

/// The current time, in nanoseconds since the runtime's epoch.
pub fn now() -> xr::Time {
    xr::Time::from_nanos(START + EPOCH.elapsed().as_nanos() as i64)
}
```

`Instant` is monotonic on every platform Rust supports. It cannot go backwards when the user changes the system clock.

!!! Warning "Tech Debt"

    A runtime that serves several applications at once has to use the same epoch for all of them. Our demo runtime is loaded into each application separately (as a shared library), so every process gets its own clock. We'll address this in a later chapter, when we split the runtime into a shared service process (and take the epoch from there).

## The event queue

OpenXR reports almost everything asynchronous as an _event_. An event that describes something that happened carries the time it happened at, from the clock above. The application asks for one at a time with `xrPollEvent`, and gets `XR_EVENT_UNAVAILABLE` when the queue is empty. There is no callback and no blocking wait: the application is expected to poll regularly, and the answer is a success code either way.

The queue needs a type for the things it stores. That type is ours, not the API's, because the API works with a byte buffer. Create `src/events.rs`:

```rust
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
                // `next`, and its remaining fields start where `varying` starts, so writing
                // through a pointer to the structure keeps the fields in step with the header
                // instead of hardcoding offsets here.
                let event = unsafe {
                    &mut *std::ptr::from_mut(buffer).cast::<xr::EventDataSessionStateChanged>()
                };
                event.ty = xr::EventDataSessionStateChanged::TYPE;
                event.next = std::ptr::null();
                event.session = session;
                event.state = state;
                event.time = time;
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
```

`write_into` uses a guarantee the specification gives about the buffer. `XrEventDataBuffer` is a structure type, a `next` pointer, and 4000 bytes of `varying`, and the specification allows a pointer to it to be cast to any event structure whose type matches. Every event structure starts with the same type and `next` fields, and its remaining fields begin exactly where `varying` begins. So writing an `XrEventDataSessionStateChanged` over the buffer fills in the fields the application will read back, and the buffer is larger than any event, so there is room for the cast.

We queue our own enum rather than the raw buffer, because a raw pointer is not `Send` and the queue sits in a registry that application threads reach. Keeping the queue typed also means the lock only guards a small, plain value.

!!! Note

    `XR_EVENT_UNAVAILABLE` is a success code, not an error. It is positive, like `XR_SESSION_LOSS_PENDING`, and the application checks the value rather than treating every non-zero return as a failure. `XR_ERROR_EVENT_UNAVAILABLE` does not exist.

!!! Warning "Tech Debt"

    The queue never fills up, so `XrEventDataEventsLost` is never sent. A real runtime caps the queue, drops what it cannot keep, and reports how many events went missing by placing that event where the loss happened. Our `VecDeque` grows instead, which is fine while the only event is a session state change and the application drains the queue as it goes.

## Wiring it into the instance

`xrGetSystem` and `xrPollEvent` both need to get from a handle to our instance, and the systems and the queue belong to the instance, so `src/instance.rs` adds a helper and two fields. Add/update these import lines:

```rust
use std::sync::{Arc, LazyLock};

use crate::system::System;
use crate::{RUNTIME_NAME, RUNTIME_VERSION, SUPPORTED_API_VERSION, events, system};
```

Add two fields to `Instance`, below `enabled_extensions`:

```rust
    pub systems: Vec<System>,
    pub events: events::Queue,
```

`systems` is a plain `Vec` because it never changes, and `events` is a `Mutex` because it does change.

`get` is the new helper, next to `exists`:

```rust
/// Finds the instance a handle refers to, or nothing if we never handed it out.
pub fn get(instance: xr::Instance) -> Option<Arc<Instance>> {
    INSTANCES.get(instance.into_raw())
}
```

It hands out an `Arc`, so a function can drop the registry lock and keep working with the instance.

In `create_instance`, fill both fields in:

```rust
        systems: system::supported(),
        events: events::Queue::default(),
```

The queue is per instance because `xrPollEvent` takes an instance, and one instance can own several sessions. All of their events go into the same queue.

## Dispatch

Two names join the instance table in `src/dispatch.rs`:

```rust
        "xrGetSystem" => system::get_system,
        "xrPollEvent" => events::poll_event,
```

with the imports extended to `use crate::{events, system};`.

Both functions need a live instance, and `xrGetInstanceProcAddr` already rejects a null or foreign handle before it reaches the table, so neither has to re-check anything at lookup time. They still check inside, because an application can call a function pointer it kept from before the instance was destroyed.

## Build and test

Add the three modules to `src/lib.rs`:

```rust
mod dispatch;
mod events;
mod instance;
mod system;
mod time;
mod utils;
```

Then:

```bash
cargo build
```

The build succeeds with a warning for each thing that has no caller yet: the `START` constant, the `EPOCH` static and `time::now`, `events::push`, and the `SessionStateChanged` variant itself, which nothing constructs. That is expected. The next chapter is what sends the first event and stamps it with the clock.

Replace `test.py` with this:

```python
import xr

instance = xr.create_instance(xr.InstanceCreateInfo())

system_id = xr.get_system(
    instance, xr.SystemGetInfo(form_factor=xr.FormFactor.HEAD_MOUNTED_DISPLAY)
)
print("head mounted display:", system_id.value)

try:
    xr.get_system(instance, xr.SystemGetInfo(form_factor=xr.FormFactor.HANDHELD_DISPLAY))
except xr.FormFactorUnsupportedError:
    print("handheld display: unsupported")

try:
    xr.poll_event(instance)
except xr.EventUnavailable:
    print("events: none waiting")

xr.destroy_instance(instance)
print("ok")
```

`.value` is there because pyopenxr types `SystemId` as a `ctypes` integer, so printing the object shows the wrapper rather than the number.

Build and run it with `XR_RUNTIME_JSON` still pointing at the manifest, as described in [step 2](02-scaffolding.md#build-and-test):

```bash
cargo build
python test.py
```

You should see:

```
head mounted display: 1
handheld display: unsupported
events: none waiting
ok
```

The handheld line is the runtime refusing a form factor it does not support, and the application carrying on after the refusal. `events: none waiting` comes from a success code instead. pyopenxr maps every result value in the API to a class, and `XR_EVENT_UNAVAILABLE` maps to `EventUnavailable`, which is raised just like an error.

!!! Tip

    Call `xr.get_system` twice with the same form factor and compare the ids. They are equal, because the answer comes from a fixed list. An application keeps the id from the first call and hands it to everything that comes later, so a runtime that invented a new id per call would also have to remember every id it ever gave out.

## Rules that will matter later

- **A system id belongs to one instance.** `xrGetSystemProperties`, the view configuration functions and `xrCreateSession` all take an instance and a system id, and the pair has to match. An id the instance never reported is `XR_ERROR_SYSTEM_INVALID`, not `XR_ERROR_HANDLE_INVALID`. Every instance of this runtime reports the same list, so the same number happens to work everywhere, but an application may not assume that.
- **Availability can change.** Once a real device is behind the runtime, a form factor can be supported and still be unavailable, for example because the headset is unplugged. `xrGetSystem` answers `XR_ERROR_FORM_FACTOR_UNAVAILABLE`, and a later call may succeed. That is a different answer from a form factor the runtime never supports, which is `XR_ERROR_FORM_FACTOR_UNSUPPORTED`.
- **A full queue loses events.** A real runtime cannot keep every event forever. When the queue overflows, the application is told how many events went missing by an `XrEventDataEventsLost` event, placed in the queue at the point where the loss happened. Our queue is unbounded, so that event never appears.
- **Events belong to the instance, not to a session.** One queue holds the events of every session the instance owns, so an application reads the `session` field of each event. An event that names a handle the application has destroyed must not be returned at all: the specification says `xrPollEvent` discards it. There are no sessions yet, so there is nothing to drop here.

## What is still missing

The application can now ask for hardware and listen for events, but it cannot use the hardware. The next chapter creates a session against the system id, runs it through its state machine, and starts sending the events this chapter queues.
