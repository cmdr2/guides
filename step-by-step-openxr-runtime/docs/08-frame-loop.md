# 8. The frame loop

An XR application does not draw one picture. It draws one picture per refresh of the display, ninety times a second, until the user stops it. The runtime decides when each of those pictures starts and when it reaches the display. Everything in this chapter is about that loop.

Three functions sit at its centre: `xrWaitFrame`, `xrBeginFrame` and `xrEndFrame`. Every application calls all three on every frame, whatever else it does, which makes them the spine that the later chapters hang off.

This chapter adds those three functions and the state they share. It does not draw anything yet, because the application has nothing to draw into, so a frame that reaches the runtime is checked and then dropped. The next chapter adds the graphics binding and the swapchains, which is what an application needs before it can render anything, and the frames it draws end up in a file.

## The loop

The frame loop of an application looks like this:

```python
while session_is_running:
    state = xr.wait_frame(session)   # when will the next frame be shown?
    xr.begin_frame(session)          # I am starting it

    if state.should_render:
        ...render the views...

    xr.end_frame(session, xr.FrameEndInfo(
        display_time=state.predicted_display_time,
        environment_blend_mode=xr.EnvironmentBlendMode.OPAQUE,
        layer_count=0,
        layers=None,
    ))
```

`xrWaitFrame` is the only call in the API that is allowed to block. It is the runtime's throttle: it holds the application until the moment it should start drawing, and it answers with the time the runtime predicts that frame will be on the display. Every other decision in the frame, from the pose to the projection, is made against that one number.

`xrBeginFrame` marks the start of the work. It tells the runtime that the frame it handed out is being drawn, which is what lets the next `xrWaitFrame` return.

`xrEndFrame` hands over the composition layers. It is the only function in the API that can put something in front of the user's eyes, so it is also the only place where the runtime composes anything. An `xrEndFrame` with no layers is not a mistake: the specification says the display is cleared.

## The rules that hold them together

The three functions share one small state machine, and the specification is specific about each way of getting it wrong:

| Call                                            | Result                                 |
| ----------------------------------------------- | -------------------------------------- |
| `xrBeginFrame` without a successful wait        | `XR_ERROR_CALL_ORDER_INVALID`          |
| A second `xrBeginFrame` before an end           | `XR_FRAME_DISCARDED`, which is success |
| `xrEndFrame` without a successful begin         | `XR_ERROR_CALL_ORDER_INVALID`          |
| `xrWaitFrame` while the last frame is not begun | Blocks until it is begun               |
| Any of the three while the session is idle      | `XR_ERROR_SESSION_NOT_RUNNING`         |
| `xrBeginSession` starts a new session           | The frame order resets                 |

`XR_FRAME_DISCARDED` is a success code on purpose. The application has thrown away a frame it had already started, which is something a renderer does when it changes resolution or reloads a scene. There is nothing for it to fix, so the runtime reports what it did and carries on.

The blocking rule is the one that surprises people. `xrWaitFrame` may not hand out a display time while the application still has the previous one in hand, because a pipelined renderer would then run two frames ahead of the display and add latency instead of hiding it.

## The frame state

The state that all three functions share goes in `src/session.rs`. Start with the imports and the new type, above `State`:

```rust
use std::sync::{Arc, Condvar, LazyLock, Mutex};

use openxr_sys as xr;
use xr::Handle;

use crate::events::{self, Event};
use crate::instance;
use crate::system;
use crate::utils::{self, Registry};
```

```rust
/// Where the frame functions are in their cycle.
///
/// The three functions only accept the call that follows the last one: `xrWaitFrame` hands out a
/// display time, `xrBeginFrame` claims it, and `xrEndFrame` finishes the frame. Those two times
/// are the whole state machine, and they live here because they change together and always under
/// the same lock.
#[derive(Debug)]
struct Frame {
    /// A display time the application has not begun to render for yet.
    waited: Option<xr::Time>,
    /// The display time of the frame between `xrBeginFrame` and `xrEndFrame`.
    in_progress: Option<xr::Time>,
    /// The last prediction, in nanoseconds. Display times only ever move forward.
    last_prediction: i64,
}

impl Frame {
    /// The state a session is in when it starts running: nothing handed out, nothing in progress.
    fn new() -> Self {
        Self {
            waited: None,
            in_progress: None,
            last_prediction: 0,
        }
    }
}
```

Two optional times are the whole call order. `waited` is set by `xrWaitFrame` and taken by `xrBeginFrame`. `in_progress` is set by `xrBeginFrame` and taken by `xrEndFrame`. A frame is finished when both are `None`. Anything that does not fit that sequence is a call out of order, and the code below can see it by looking at those two fields.

`last_prediction` is the other half. The specification says predicted display times only ever move forward, and a clock that is adjusted backwards must not produce one that does not.

Now give the session the frame and the thing it waits on:

```rust
/// Everything the runtime remembers about one session.
#[derive(Debug)]
pub struct Session {
    /// The instance this session belongs to. Destroying the instance destroys the session.
    pub instance: xr::Instance,
    pub system_id: xr::SystemId,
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
```

and add the field to `State`:

```rust
    frame: Frame,
```

A `Condvar` is a condition variable: it lets one thread sleep on the state lock and another thread wake it when the state it is waiting for has changed. That is exactly the relationship between `xrWaitFrame` and `xrBeginFrame`, and there is no polling in between.

Create it in `xrCreateSession`, next to the state:

```rust
        frame_begun: Condvar::new(),
```

and reset the frame in the two places that start or stop a session. In `xrBeginSession`, inside the block that takes the lock:

```rust
        // Beginning a session resets the frame functions as well: an application that was in the
        // middle of a frame when it ended the last session starts the new one from the top.
        state.frame = Frame::new();
```

In `xrEndSession`, next to the state change:

```rust
        state.frame = Frame::new();
        // A thread blocked in `xrWaitFrame` has to find out that the session is no longer running.
        session_obj.frame_begun.notify_all();
```

The specification asks for the reset on begin. The wakeup on end is ours: a thread that is asleep inside `xrWaitFrame` when the session stops has to come back and see it, and it cannot wait for a `xrBeginFrame` that will never come.

## xrWaitFrame

Add this to `src/session.rs`, below `xrEndSession`:

```rust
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
    // handed out last time has been begun.
    if state.frame.waited.is_some() {
        log::warn!("xrWaitFrame: blocking until the last display time is begun");
    }
    while state.frame.waited.is_some() {
        state = session_obj.frame_begun.wait(state).unwrap();
        if !state.running {
            return xr::Result::ERROR_SESSION_NOT_RUNNING;
        }
    }

    // Throttling happens here and nowhere else: the application starts the next frame when the
    // next display interval begins. Rounding up to a multiple of the period puts the start times
    // on the display's grid instead of on the application's.
    let period = display_period().as_nanos();
    let now = utils::time_now().as_nanos();
    let predicted = (now.div_euclid(period) * period + period).max(state.frame.last_prediction + 1);

    let sleep = predicted - now;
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

    let predicted = xr::Time::from_nanos(predicted);
    state.frame.waited = Some(predicted);
    state.frame.last_prediction = predicted.as_nanos();

    frame_state_out.predicted_display_time = predicted;
    // There is no other application and no modal dialog in front of this session, so the
    // application always renders. A runtime with more than one session would not be this simple.
    frame_state_out.should_render = xr::TRUE;

    log::debug!("xrWaitFrame: display time {}", predicted.as_nanos());
    xr::Result::SUCCESS
}
```

The prediction is a rounding, not a clock. `now.div_euclid(period) * period` is the start of the display interval the runtime is inside, and adding one period is the start of the next one. Because the sum is taken from the epoch and not from when the application started, every session on the machine lands on the same grid.

The other half of the rule matters more in practice. If the application finished the last frame quickly, this call sleeps. If it took longer than a period, the call returns immediately, because the next interval has already begun. A runtime cannot make an application faster by throttling it, and it must not try: a late frame is late.

`predictedDisplayPeriod` tells the application how long one interval is, so a pipelined renderer can work out which of the next few intervals it is aiming for. `shouldRender` is `XR_FALSE` when the runtime does not want a frame drawn, for example while the session is `SYNCHRONIZED` and the user is in a system menu. This runtime has nowhere to hide a frame and no user, so it always says yes.

!!! Note

    The prediction could be much better. The specification asks for the time the frame will actually be displayed, which is the start of the interval plus however long the compositor takes. We return the start of the interval, so we are early by the composition time. The compositor chapter cares, because a pose that is a few milliseconds off shows as judder.

## xrBeginFrame

```rust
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

    let Some(display_time) = state.frame.waited.take() else {
        // Beginning twice without ending in between throws the frame that was in progress away.
        // That is a success code, because the application has nothing to fix and should carry on.
        return if state.frame.in_progress.is_some() {
            log::warn!("xrBeginFrame: discarded the frame that was in progress");
            xr::Result::FRAME_DISCARDED
        } else {
            xr::Result::ERROR_CALL_ORDER_INVALID
        };
    };

    state.frame.in_progress = Some(display_time);
    // The frame this display time belongs to is being drawn, so `xrWaitFrame` may hand out the
    // next one.
    session_obj.frame_begun.notify_all();
    xr::Result::SUCCESS
}
```

Taking the display time out of `waited` is what makes this function safe to call once per wait. The `else` branch is the two ways to have no display time: with a frame already in progress, the application has begun twice, and the second begin discards the first frame. Without one, there was no wait at all.

The frame that was discarded is left in progress rather than cleared. An application that gets `XR_FRAME_DISCARDED` can still end the frame it was working on, and the alternative would be to report a second error for the end of a frame the runtime itself threw away.

## xrEndFrame

```rust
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
    // Every end needs a begin before it, and taking the display time is what marks the frame as
    // finished.
    let Some(display_time) = state.frame.in_progress.take() else {
        // The application ended a frame it never began, so the display time it is still holding
        // goes with it. Keeping it would make the next `xrWaitFrame` wait for a begin that is
        // never coming.
        state.frame.waited = None;
        return xr::Result::ERROR_CALL_ORDER_INVALID;
    };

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

    log::debug!(
        "xrEndFrame: display time {}, {} layers",
        display_time.as_nanos(),
        end_info.layer_count
    );
    xr::Result::SUCCESS
}
```

Four things are worth pointing at.

The display time is taken out of the state before the checks that follow it, so an error still ends the frame. The specification says an application should discard a frame that `xrEndFrame` rejected rather than submit it again, which only works if the runtime has already moved on.

The error for a frame that was never begun also drops the display time the application is still holding. That time belongs to a frame the application never started, and without this the next `xrWaitFrame` would block waiting for it forever. A call order mistake should not hang the process.

The environment blend mode is the only field of `XrFrameEndInfo` besides the layers that tells the compositor what to do. `OPAQUE` means the picture covers the world completely, which is true of a headset with no camera. `ADDITIVE` and `ALPHA_BLEND` are for optical see-through glasses, and a runtime that has no such display must refuse them rather than show something wrong.

`XrFrameEndInfo::displayTime` is not compared with the prediction from `xrWaitFrame`. The specification only says it should be computed from it, and a runtime that rejects a slightly different time breaks the pipelined renderers that compute their own.

!!! Warning "Tech Debt"

    A successful frame ends here and nothing happens to it. The specification says a frame with no layers clears the display, and this runtime does not even do that: there is no display and no compositor. Once the application has images to submit, a dropped frame will be a visible bug instead of an empty one.

## Dispatch

Three names in `instance_function`, next to `xrRequestExitSession`, in `src/lib.rs`:

```rust
        "xrWaitFrame" => session::wait_frame,
        "xrBeginFrame" => session::begin_frame,
        "xrEndFrame" => session::end_frame,
```

## Build and test

Replace `test.py`:

```python
import xr

instance = xr.create_instance(xr.InstanceCreateInfo())

system_id = xr.get_system(
    instance, xr.SystemGetInfo(form_factor=xr.FormFactor.HEAD_MOUNTED_DISPLAY)
)

session = xr.create_session(instance, xr.SessionCreateInfo(system_id=system_id))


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

for frame in range(12):
    state = xr.wait_frame(session, xr.FrameWaitInfo())
    print(
        f"frame {frame}: display time {state.predicted_display_time},"
        f" period {state.predicted_display_period},"
        f" should render {bool(state.should_render)}"
    )

    xr.begin_frame(session, xr.FrameBeginInfo())
    xr.end_frame(
        session,
        xr.FrameEndInfo(
            display_time=state.predicted_display_time,
            environment_blend_mode=xr.EnvironmentBlendMode.OPAQUE,
            layer_count=0,
            layers=None,
        ),
    )

xr.request_exit_session(session)
assert next_state() == xr.SessionState.STOPPING

xr.end_session(session)
assert next_state() == xr.SessionState.IDLE
assert next_state() == xr.SessionState.EXITING

xr.destroy_session(session)
xr.destroy_instance(instance)
print("ok")
```

Build and run:

```bash
cargo build
python test.py
```

You should see:

```
state: IDLE at 1000000100ns
state: READY at 1000001800ns
state: SYNCHRONIZED at 1000104000ns
state: VISIBLE at 1000104800ns
state: FOCUSED at 1000105400ns
frame 0: display time 1011111101, period 11111111, should render True
frame 1: display time 1022222212, period 11111111, should render True
frame 2: display time 1033333323, period 11111111, should render True
frame 3: display time 1044444434, period 11111111, should render True
frame 4: display time 1055555545, period 11111111, should render True
frame 5: display time 1066666656, period 11111111, should render True
frame 6: display time 1077777767, period 11111111, should render True
frame 7: display time 1088888878, period 11111111, should render True
frame 8: display time 1099999989, period 11111111, should render True
frame 9: display time 1111111100, period 11111111, should render True
frame 10: display time 1122222211, period 11111111, should render True
frame 11: display time 1133333322, period 11111111, should render True
state: STOPPING at 1133746600ns
state: IDLE at 1133789200ns
state: EXITING at 1133790200ns
ok
```

Every display time is exactly 11,111,111 nanoseconds after the one before it. Nothing happens inside the loop, so the application arrives back at `xrWaitFrame` long before the next interval and the runtime sleeps for the rest of it. The clock starts one second in, which is why the first one is a little after 1000000000.

!!! Tip

    Put some work inside the loop and watch the throttle react:

    ```python
    import time
    ...
    xr.begin_frame(session, xr.FrameBeginInfo())
    time.sleep(0.02)
    ```

    Twenty milliseconds is longer than one interval, so the display times now step by two periods: `1011111101`, `1033333323`, `1055555545`. The runtime never shortens an interval to catch up, it just predicts the next one that is still in the future.

!!! Tip

    To see the error paths from the table, break the call order on purpose. Calling `xr.begin_frame` twice raises `FrameDiscarded` in Python and the frame can still be ended. Calling `xr.end_frame` without a begin raises `CallOrderInvalidError`. Calling `xr.wait_frame` twice without a begin blocks, because that is what the specification asks for: the runtime logs `xrWaitFrame: blocking until the last display time is begun` and waits for a begin that will never come.

## Rules that will matter later

- **The throttle is a lower bound, not a schedule.** `xrWaitFrame` returns no earlier than the next interval, and later if the application is slow. A runtime that throttles by sleeping a fixed period drifts away from the display, and every pose it reports with drifts with it.
- **One display time per frame.** The application renders against the time `xrWaitFrame` returned, and `xrEndFrame` names the same time back. `xrLocateViews` and `xrLocateSpace` take it, so the pose and the picture agree.
- **The layer count is checked here.** From the swapchain chapter on, `layerCount` is no longer zero, and this function has to check every layer: the type, the swapchain's released image, and the rect inside it. All three errors come out of this one function.
- **A frame does not wait for the GPU.** `xrEndFrame` is allowed to return before the picture is on the display, and `xrWaitFrame` is what keeps the application in step with it. A runtime that blocks in `xrEndFrame` adds latency without improving pacing.
- **`xrWaitFrame` may run on another thread.** The specification allows the wait to be called from a different thread than the begin and the end, which is why the display time is passed through the session rather than kept in a thread-local anywhere.
- **The session state limits the loop.** Nothing in this chapter checks the session state in `xrEndFrame` beyond `running`. A real runtime stops accepting frames when the session moves to `STOPPING` or `LOSS_PENDING`, and that check belongs with the state machine it reads.

## What is still missing

The loop turns at the right rate, but the frame it turns on is empty, because the application has nowhere to draw. Before it can render, an application needs a graphics binding to say which API it will use, and swapchains to hand it images of the right size. The next chapter adds both, and a frame that ends with something the application drew, written out to a file.
