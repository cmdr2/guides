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
