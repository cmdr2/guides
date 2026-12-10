import ctypes
import sys

import glfw
import xr
from OpenGL import GL


def graphics_binding():
    """The structure that says which API the application renders with."""
    if sys.platform == "win32":
        return xr.GraphicsBindingOpenGLWin32KHR()
    if sys.platform == "darwin":
        # OpenXR has no OpenGL binding structure for macOS. The runtime assumes OpenGL when the
        # chain is empty.
        return None
    return xr.GraphicsBindingOpenGLXlibKHR()


# A hidden window is enough: everything is drawn into the runtime's textures, not into the window.
glfw.init()
glfw.window_hint(glfw.VISIBLE, glfw.FALSE)
glfw.window_hint(glfw.CONTEXT_VERSION_MAJOR, 3)
glfw.window_hint(glfw.CONTEXT_VERSION_MINOR, 3)
glfw.window_hint(glfw.OPENGL_PROFILE, glfw.OPENGL_CORE_PROFILE)
glfw.window_hint(glfw.OPENGL_FORWARD_COMPAT, glfw.TRUE)
window = glfw.create_window(64, 64, "demo", None, None)
glfw.make_context_current(window)
print("OpenGL:", GL.glGetString(GL.GL_VERSION).decode())

VERTEX = """#version 330 core
layout(location = 0) in vec2 position;
uniform float angle;
void main() {
    float c = cos(angle);
    float s = sin(angle);
    gl_Position = vec4(mat2(c, s, -s, c) * position, 0.0, 1.0);
}
"""

FRAGMENT = """#version 330 core
out vec4 colour;
uniform vec3 tint;
void main() {
    colour = vec4(tint, 1.0);
}
"""


def build_program():
    def compile_shader(kind, source):
        shader = GL.glCreateShader(kind)
        GL.glShaderSource(shader, source)
        GL.glCompileShader(shader)
        assert GL.glGetShaderiv(shader, GL.GL_COMPILE_STATUS), GL.glGetShaderInfoLog(shader)
        return shader

    program = GL.glCreateProgram()
    GL.glAttachShader(program, compile_shader(GL.GL_VERTEX_SHADER, VERTEX))
    GL.glAttachShader(program, compile_shader(GL.GL_FRAGMENT_SHADER, FRAGMENT))
    GL.glLinkProgram(program)
    assert GL.glGetProgramiv(program, GL.GL_LINK_STATUS), GL.glGetProgramInfoLog(program)
    return program


program = build_program()
angle_location = GL.glGetUniformLocation(program, "angle")
tint_location = GL.glGetUniformLocation(program, "tint")

vao = GL.glGenVertexArrays(1)
GL.glBindVertexArray(vao)
buffer = GL.glGenBuffers(1)
GL.glBindBuffer(GL.GL_ARRAY_BUFFER, buffer)
triangle = (ctypes.c_float * 6)(-0.6, -0.5, 0.6, -0.5, 0.0, 0.6)
GL.glBufferData(GL.GL_ARRAY_BUFFER, ctypes.sizeof(triangle), triangle, GL.GL_STATIC_DRAW)
GL.glVertexAttribPointer(0, 2, GL.GL_FLOAT, GL.GL_FALSE, 0, None)
GL.glEnableVertexAttribArray(0)
GL.glBindVertexArray(0)

instance = xr.create_instance(
    xr.InstanceCreateInfo(enabled_extension_names=["XR_KHR_opengl_enable"])
)
system_id = xr.get_system(
    instance, xr.SystemGetInfo(form_factor=xr.FormFactor.HEAD_MOUNTED_DISPLAY)
)

session = xr.create_session(
    instance, xr.SessionCreateInfo(system_id=system_id, next=graphics_binding())
)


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

formats = xr.enumerate_swapchain_formats(session)
print("swapchain formats:", [hex(format) for format in formats])

views = xr.enumerate_view_configuration_views(
    instance, system_id, xr.ViewConfigurationType.PRIMARY_STEREO
)

swapchains = []
images = []
framebuffers = {}
for view in views:
    swapchain = xr.create_swapchain(
        session,
        xr.SwapchainCreateInfo(
            usage_flags=xr.SwapchainUsageFlags.COLOR_ATTACHMENT_BIT
            | xr.SwapchainUsageFlags.SAMPLED_BIT,
            format=formats[0],
            sample_count=1,
            width=view.recommended_image_rect_width,
            height=view.recommended_image_rect_height,
            face_count=1,
            array_size=1,
            mip_count=1,
        ),
    )
    swapchains.append(swapchain)

    swapchain_images = xr.enumerate_swapchain_images(
        swapchain, xr.SwapchainImageOpenGLKHR
    )
    images.append(swapchain_images)
    print(
        f"swapchain {len(swapchains) - 1}: "
        f"{view.recommended_image_rect_width}x{view.recommended_image_rect_height}, "
        f"textures {[image.image for image in swapchain_images]}"
    )

    for image in swapchain_images:
        framebuffer = GL.glGenFramebuffers(1)
        GL.glBindFramebuffer(GL.GL_FRAMEBUFFER, framebuffer)
        GL.glFramebufferTexture2D(
            GL.GL_FRAMEBUFFER,
            GL.GL_COLOR_ATTACHMENT0,
            GL.GL_TEXTURE_2D,
            image.image,
            0,
        )
        status = GL.glCheckFramebufferStatus(GL.GL_FRAMEBUFFER)
        assert status == GL.GL_FRAMEBUFFER_COMPLETE, hex(status)
        framebuffers[image.image] = framebuffer
GL.glBindFramebuffer(GL.GL_FRAMEBUFFER, 0)

for frame in range(5):
    state = xr.wait_frame(session, xr.FrameWaitInfo())
    xr.begin_frame(session, xr.FrameBeginInfo())

    for eye, swapchain in enumerate(swapchains):
        index = xr.acquire_swapchain_image(swapchain, xr.SwapchainImageAcquireInfo())
        xr.wait_swapchain_image(
            swapchain, xr.SwapchainImageWaitInfo(timeout=xr.INFINITE_DURATION)
        )

        view = views[eye]
        GL.glBindFramebuffer(GL.GL_FRAMEBUFFER, framebuffers[images[eye][index].image])
        GL.glViewport(
            0, 0, view.recommended_image_rect_width, view.recommended_image_rect_height
        )
        GL.glClearColor(0.05 * eye, 0.1, 0.2 - 0.05 * eye, 1.0)
        GL.glClear(GL.GL_COLOR_BUFFER_BIT)

        GL.glUseProgram(program)
        GL.glUniform1f(angle_location, 0.4 * frame + 0.8 * eye)
        GL.glUniform3f(tint_location, 0.9 - 0.7 * eye, 0.6, 0.2 + 0.7 * eye)
        GL.glBindVertexArray(vao)
        GL.glDrawArrays(GL.GL_TRIANGLES, 0, 3)
        GL.glBindVertexArray(0)
        GL.glUseProgram(0)

        xr.release_swapchain_image(swapchain, xr.SwapchainImageReleaseInfo())

    print(f"frame {frame}: display time {state.predicted_display_time}")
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

for swapchain in swapchains:
    xr.destroy_swapchain(swapchain)
xr.destroy_session(session)
xr.destroy_instance(instance)
glfw.terminate()
print("ok")
