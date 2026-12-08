# 7. View configurations

In the [session chapter](06-session.md), `xrBeginSession` accepted `PRIMARY_STEREO` because that value was written into the runtime. The application had no way to ask what a system supports, or how many views it has to render.

This chapter adds the three functions of the specification's [View Configurations](https://registry.khronos.org/OpenXR/specs/1.1/html/xrspec.html#view_configurations) chapter, which answer both questions, and replaces the hardcoded check with one that asks the system.

## What a view configuration is

A view configuration is a named set of views, and a view is one image the application renders. The name fixes both the count and the meaning of each index:

* `PRIMARY_MONO` has one view, for a single screen.
* `PRIMARY_STEREO` has two, with index 0 as the left eye and index 1 as the right eye.
* `PRIMARY_STEREO_WITH_FOVEATED_INSET` has four, which adds two higher resolution insets for foveated rendering.

The application picks one when it calls `xrBeginSession`, and it stays chosen until the session ends. Everything the session renders is expressed against that configuration: a projection layer carries one projection per view, in index order.

!!! Warning "Tech Debt"

	The demo runtime supports `PRIMARY_STEREO` and nothing else. Mono would need one image and foveated inset four, so each configuration added here is another shape that the swapchain chapter has to handle. One is enough to get through it.

!!! Note

	`fovMutable` is the other field of `XrViewConfigurationProperties`. It is `XR_TRUE` when the application may ask for a different field of view than the display was built for, which is useful for projectors and CAVE setups. We answer `XR_FALSE`, because a head mounted display has fixed optics.

## Where the numbers live

The system already has a form factor. Now it also has its view configurations, with the size of each view. In `src/system.rs`:

```rust
/// The size of one eye's panel in the demo headset, in pixels.
///
/// A real runtime asks the platform driver for these. Nothing here is measured, so the numbers
/// are borrowed from a common headset to make the output of the examples look plausible.
const PANEL_WIDTH: u32 = 2064;
const PANEL_HEIGHT: u32 = 2208;
```

```rust
#[derive(Clone, Debug)]
pub struct System {
    pub form_factor: xr::FormFactor,
    pub view_configurations: Vec<ViewConfiguration>,
}

/// One of the view configurations a system supports, with its views.
#[derive(Clone, Debug)]
pub struct ViewConfiguration {
    pub view_configuration_type: xr::ViewConfigurationType,
    /// One entry per view, in the order the configuration type defines.
    pub views: Vec<View>,
}

/// The size and sample count a single view can be rendered at.
///
/// This is our own type rather than `XrViewConfigurationView` because two of its fields belong to
/// the application: the structure type, and the chain the application may have attached to it.
#[derive(Clone, Copy, Debug)]
pub struct View {
    pub recommended_image_rect_width: u32,
    pub max_image_rect_width: u32,
    pub recommended_image_rect_height: u32,
    pub max_image_rect_height: u32,
    pub recommended_swapchain_sample_count: u32,
    pub max_swapchain_sample_count: u32,
}

impl View {
    /// The one view size this runtime offers, used for both eyes.
    fn demo() -> Self {
        Self {
            recommended_image_rect_width: PANEL_WIDTH,
            max_image_rect_width: PANEL_WIDTH,
            recommended_image_rect_height: PANEL_HEIGHT,
            max_image_rect_height: PANEL_HEIGHT,
            // The runtime does not render anything yet, so it asks for no multisampling. The
            // swapchain chapter is where a real value starts to matter.
            recommended_swapchain_sample_count: 1,
            max_swapchain_sample_count: 1,
        }
    }
}
```

and `supported()` becomes:

```rust
pub fn supported() -> Vec<System> {
    vec![System {
        form_factor: xr::FormFactor::HEAD_MOUNTED_DISPLAY,
        view_configurations: vec![ViewConfiguration {
            view_configuration_type: xr::ViewConfigurationType::PRIMARY_STEREO,
            // Left eye first, then right eye, as the specification requires for stereo.
            views: vec![View::demo(), View::demo()],
        }],
    }]
}
```

`View` is our own type rather than `XrViewConfigurationView`. The API structure starts with `type` and `next`, and both of those belong to the application: it says what type it is passing, and it may hang extension structures off the chain. A runtime that kept the API struct internally would have to remember not to write those two fields back. Keeping our own type makes the split obvious, and the enumeration function below copies field by field.

Recommended equal to max is honest for this runtime. A real one can recommend a size smaller than the panel supports and still accept rects up to the max.

The sample counts are about multisampling a view, not about the swapchain format. The specification wants them per view because a foveated setup can sample the insets differently from the wide view. `1` means no multisampling, which is all a runtime that renders nothing can ask for.

!!! Warning "Tech Debt"

	The panel size and the sample counts are invented. A real runtime asks the platform driver for the resolution of each eye's display and for the sample counts the compositor can handle. Nothing here is measured, so the numbers are borrowed from a common headset to make the examples look plausible.

One accessor lets the three functions and `xrBeginSession` look configurations up the same way:

```rust
impl System {
    /// Finds the configuration of a given type, if this system supports it.
    pub fn view_configuration(
        &self,
        view_configuration_type: xr::ViewConfigurationType,
    ) -> Option<&ViewConfiguration> {
        self.view_configurations
            .iter()
            .find(|configuration| configuration.view_configuration_type == view_configuration_type)
    }
}
```

## The runtime answers instead of guessing

The check in `xrBeginSession` can now ask the system. In `src/session.rs`, replace the hardcoded comparison with this, above the block that takes the state lock:

```rust
    // The session can only run a view configuration its system knows how to render.
    let Ok(system) = system::lookup(entry.instance, entry.system_id) else {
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
```

and delete the four lines that compared against `PRIMARY_STEREO`. The rest of the function is unchanged, and the error code the application sees is the same. What changed is who decides.

The session chapter could not have written this check, because there was no way for an application to ask what a system supports, and nowhere for the runtime to keep the answer. The check is three lines now that both exist.

## Enumerating view configurations

The first of the three functions, below `get_system`:

```rust
pub unsafe extern "system" fn enumerate_view_configurations(
    instance: xr::Instance,
    system_id: xr::SystemId,
    capacity: u32,
    count: *mut u32,
    view_configuration_types: *mut xr::ViewConfigurationType,
) -> xr::Result {
    if count.is_null() {
        return xr::Result::ERROR_VALIDATION_FAILURE;
    }
    let system = match lookup(instance, system_id) {
        Ok(system) => system,
        Err(error) => return error,
    };

    let total = system.view_configurations.len();
    unsafe { *count = total as u32 };

    // capacity == 0 is an app asking for the count
    if capacity == 0 {
        return xr::Result::SUCCESS;
    }
    if view_configuration_types.is_null() {
        return xr::Result::ERROR_VALIDATION_FAILURE;
    }
    if (capacity as usize) < total {
        return xr::Result::ERROR_SIZE_INSUFFICIENT;
    }

    for (index, configuration) in system.view_configurations.iter().enumerate() {
        unsafe {
            *view_configuration_types.add(index) = configuration.view_configuration_type;
        }
    }
    xr::Result::SUCCESS
}
```

This is the [two-call idiom](https://registry.khronos.org/OpenXR/specs/1.1/html/xrspec.html#fundamentals-buffer-size-parameters) from the extension enumeration in [step 4](04-instance.md#enumerating-extensions), with an array of enums instead of an array of structs. Count in both passes, `XR_ERROR_SIZE_INSUFFICIENT` when the application's buffer is too small.

`lookup` can fail two ways, and both errors pass straight through. A bad instance handle is `XR_ERROR_HANDLE_INVALID`, and a system id this instance never reported is `XR_ERROR_SYSTEM_INVALID`. The application can tell those apart, so the runtime should not flatten them.

!!! Note

	The specification says a runtime must return identical contents for the lifetime of the instance. We do, because the list is a constant. A runtime that discovers hardware later, or that changes resolution on the fly, has to keep its answers stable per instance instead.

## View configuration properties

```rust
pub unsafe extern "system" fn get_view_configuration_properties(
    instance: xr::Instance,
    system_id: xr::SystemId,
    view_configuration_type: xr::ViewConfigurationType,
    properties: *mut xr::ViewConfigurationProperties,
) -> xr::Result {
    if properties.is_null() {
        return xr::Result::ERROR_VALIDATION_FAILURE;
    }
    let system = match lookup(instance, system_id) {
        Ok(system) => system,
        Err(error) => return error,
    };

    let properties = unsafe { &mut *properties };
    if properties.ty != xr::ViewConfigurationProperties::TYPE {
        log::error!("xrGetViewConfigurationProperties: unexpected type");
        return xr::Result::ERROR_VALIDATION_FAILURE;
    }

    let Some(configuration) = system.view_configuration(view_configuration_type) else {
        log::error!(
            "xrGetViewConfigurationProperties: {view_configuration_type:?} is not supported"
        );
        return xr::Result::ERROR_VIEW_CONFIGURATION_TYPE_UNSUPPORTED;
    };

    properties.view_configuration_type = configuration.view_configuration_type;
    // A panel that does not move cannot change its field of view, so the application cannot ask
    // for a different one.
    properties.fov_mutable = xr::FALSE;
    xr::Result::SUCCESS
}
```

In this function the view configuration arrives as an argument, not as a field of the structure. `XrViewConfigurationType` is the third parameter, and the structure it fills is an output that repeats it. Getting that backwards is an easy mistake, and the check on `properties.ty` catches an application that passes the wrong structure entirely.

## Enumerating views

```rust
pub unsafe extern "system" fn enumerate_view_configuration_views(
    instance: xr::Instance,
    system_id: xr::SystemId,
    view_configuration_type: xr::ViewConfigurationType,
    capacity: u32,
    count: *mut u32,
    views: *mut xr::ViewConfigurationView,
) -> xr::Result {
    if count.is_null() {
        return xr::Result::ERROR_VALIDATION_FAILURE;
    }
    let system = match lookup(instance, system_id) {
        Ok(system) => system,
        Err(error) => return error,
    };

    let Some(configuration) = system.view_configuration(view_configuration_type) else {
        log::error!(
            "xrEnumerateViewConfigurationViews: {view_configuration_type:?} is not supported"
        );
        return xr::Result::ERROR_VIEW_CONFIGURATION_TYPE_UNSUPPORTED;
    };

    let total = configuration.views.len();
    unsafe { *count = total as u32 };

    if capacity == 0 {
        return xr::Result::SUCCESS;
    }
    if views.is_null() {
        return xr::Result::ERROR_VALIDATION_FAILURE;
    }
    if (capacity as usize) < total {
        return xr::Result::ERROR_SIZE_INSUFFICIENT;
    }

    for (index, view) in configuration.views.iter().enumerate() {
        let entry = unsafe { &mut *views.add(index) };
        entry.ty = xr::ViewConfigurationView::TYPE;
        // `next` is the application's chain, not ours. We have no extension structures to add, so
        // it is left exactly as the application passed it in.
        entry.recommended_image_rect_width = view.recommended_image_rect_width;
        entry.max_image_rect_width = view.max_image_rect_width;
        entry.recommended_image_rect_height = view.recommended_image_rect_height;
        entry.max_image_rect_height = view.max_image_rect_height;
        entry.recommended_swapchain_sample_count = view.recommended_swapchain_sample_count;
        entry.max_swapchain_sample_count = view.max_swapchain_sample_count;
    }

    xr::Result::SUCCESS
}
```

The count is written before the capacity checks. As in the other two functions, it is the number of views the configuration has, not the number the application asked for.

The field-by-field copy is why we keep our own `View` type. `XrViewConfigurationView` may arrive with a chain behind it, for example `XrViewConfigurationViewFovEPIC` or `XrViewConfigurationDepthRangeEXT`, and both are the application's to fill in and ours to leave alone. Writing the whole structure would silently cut that chain off.

!!! Tip

	`recommendedImageRectWidth` and `maxImageRectWidth` are the ones to read first when a rendering bug looks like a stretched image. The recommended size is what the runtime wants the application to render; the max is the cap on what it will accept. Applications that ignore the recommendation usually still work, and look wrong.

## Dispatch

Three names in `instance_function`, next to `xrGetSystem`:

```rust
        "xrEnumerateViewConfigurations" => system::enumerate_view_configurations,
        "xrGetViewConfigurationProperties" => system::get_view_configuration_properties,
        "xrEnumerateViewConfigurationViews" => system::enumerate_view_configuration_views,
```

They live in `system.rs` because all three take an instance and a system id and answer questions about the hardware. A runtime with several platform backends would probably split them out.

## Build and test

Replace `test.py`:

```python
import xr

instance = xr.create_instance(xr.InstanceCreateInfo())

system_id = xr.get_system(
    instance, xr.SystemGetInfo(form_factor=xr.FormFactor.HEAD_MOUNTED_DISPLAY)
)
print("system:", system_id.value)

configurations = xr.enumerate_view_configurations(instance, system_id)
print("view configurations:", [xr.ViewConfigurationType(c).name for c in configurations])

properties = xr.get_view_configuration_properties(
    instance, system_id, xr.ViewConfigurationType.PRIMARY_STEREO
)
print("fov mutable:", properties.fov_mutable)

views = xr.enumerate_view_configuration_views(
    instance, system_id, xr.ViewConfigurationType.PRIMARY_STEREO
)
for index, view in enumerate(views):
    print(
        f"view {index}: {view.recommended_image_rect_width}x"
        f"{view.recommended_image_rect_height}"
        f" (max {view.max_image_rect_width}x{view.max_image_rect_height}),"
        f" samples {view.recommended_swapchain_sample_count}"
        f"/{view.max_swapchain_sample_count}"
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

try:
    xr.begin_session(
        session,
        xr.SessionBeginInfo(
            primary_view_configuration_type=xr.ViewConfigurationType.PRIMARY_MONO
        ),
    )
except xr.ViewConfigurationTypeUnsupportedError:
    print("mono: unsupported, as expected")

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

Build and run:

```bash
cargo build
python test.py
```

You should see:

```
system: 1
view configurations: ['PRIMARY_STEREO']
fov mutable: 0
view 0: 2064x2208 (max 2064x2208), samples 1/1
view 1: 2064x2208 (max 2064x2208), samples 1/1
state: IDLE at 1000000100ns
state: READY at 1000001800ns
mono: unsupported, as expected
state: SYNCHRONIZED at 1000165000ns
state: VISIBLE at 1000165700ns
state: FOCUSED at 1000166000ns
state: STOPPING at 1000224300ns
state: IDLE at 1000235200ns
state: EXITING at 1000235600ns
ok
```

The mono attempt is where the two chapters differ. In the [previous chapter](06-session.md) that call failed as well, because the runtime had the answer hardcoded. Now the application can ask first, get one entry back, and see for itself that mono is not on the list. The error code is the same, but the application no longer has to find out by failing.

`fov mutable: 0` is pyopenxr printing the `XrBool32` as a number rather than a Python boolean.

!!! Tip

	Ask for a view configuration the runtime does not have, say `PRIMARY_STEREO_WITH_FOVEATED_INSET`, in both `xrGetViewConfigurationProperties` and `xrEnumerateViewConfigurationViews`. Both should answer `XR_ERROR_VIEW_CONFIGURATION_TYPE_UNSUPPORTED` rather than an empty list, and the specification requires it.

## Rules that will matter later

* **The view count is the length of a layer's view array.** A projection layer for `PRIMARY_STEREO` has to carry exactly two `XrCompositionLayerProjectionView` entries, index 0 left and 1 right. The swapchain chapter is where the count starts to matter, and the frame loop is where it is checked.
* **Rect sizes are recommendations with a cap.** Nothing stops an application from rendering at the max size, or at a smaller one, as long as it stays inside the max. The runtime has to accept any rect up to the cap.
* **Sample counts are about multisampling.** They are not related to the swapchain format, and the two numbers are a recommendation and a ceiling, not a fixed pair.
* **`fovMutable` is per configuration, not per view.** Core OpenXR has no way to ask for a different per-eye field of view, and a runtime that reports `XR_FALSE` is saying the application should not try.
* **The answers are stable for the instance.** An application may cache them, which means a runtime that changes its mind has to use a new instance to do it.

## What is still missing

The application now knows everything about the session except how to draw into it. The next chapter covers swapchains, the images the runtime hands out for each view, and then the frame loop that puts them on the display.
