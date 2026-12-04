<!--
Copyright (c) 2025-2026, Sascha Willems
SPDX-License-Identifier: CC-BY-SA-4.0
-->

# Step 1: Project setup

Before writing Vulkan code, we need a build that compiles a `main.cpp` and puts the executable somewhere the debugger can run it. [Step 0](00-scaffolding.md) left us with exactly that: a CMake file, an `assets` folder, the vendored `external` loaders and an empty `main.cpp`. From here on we only add our own code to that file.

## The build file

We won't change `CMakeLists.txt`, but it's worth knowing what it does. The interesting parts are:

```cmake
add_executable(${NAME} main.cpp assets/shader.slang)
target_compile_definitions(${NAME} PRIVATE VK_NO_PROTOTYPES)
target_compile_features(${NAME} PRIVATE cxx_std_20)
target_link_libraries(${NAME} PRIVATE SDL3::SDL3 ktx ${Slang_LIBRARY})
```

`main.cpp` is the only C++ file in the executable. `assets/shader.slang` is listed so IDEs show it in the project, but it isn't compiled by CMake; our application compiles it through Slang at runtime.

`VK_NO_PROTOTYPES` stops the Vulkan headers from declaring the Vulkan functions as normal imports. We'll load them through Volk instead, which is why every Vulkan function call in the code works without linking against `vulkan-1.lib` directly. If you forget about this, you'll get linker errors for functions like `vkCreateInstance`.

The target also sets the debugger's working directory to the project folder:

```cmake
set_target_properties(${NAME} PROPERTIES DEBUGGER_WORKING_DIRECTORY ${CMAKE_CURRENT_SOURCE_DIR})
```

That matters because the code opens files like `assets/suzanne.obj` with relative paths.

!!! Tip

	The `VULKAN_SDK` environment variable is used to find the SDK's include and library folders. If CMake warns that it can't find the SDK, set that variable to your SDK install path and generate the build again.

## Generate and build

From the project folder, generate the project files:

```bash
cmake -B build -G "Visual Studio 17 2022"
```

If you're not on Windows, or you prefer a different generator, use one of these instead:

```bash
cmake -B build -G Ninja
cmake -B build -G "Unix Makefiles"
```

Then build:

```bash
cmake --build build --config Debug
```

The first configure may download SDL3 if it isn't installed, so it can take a couple of minutes. The executable is written to `build/bin` (or `build/bin/Debug` with Visual Studio).

Go ahead and configure now. The build will fail at the link step until we add a `main` function in the next step, because an empty source file has no entry point. That's expected. If the configure step finds the SDK and SDL3, the rest of the guide will build.

!!! Warning

	Always run the application from the project folder, not from `build/bin`. The first thing the code does is check for the `assets` folder, and it will exit if it can't find it.

## Validation layers

While you're here, open the Vulkan Configurator from the SDK and enable the validation layers. They'll report missing `sType` values, wrong image layouts, invalid usage flags and most other mistakes we're going to make along the way. Without them, Vulkan often just renders nothing or crashes somewhere unrelated.

!!! Note

	The validation layers are the single most useful tool when learning Vulkan. Turn them on before step 2 and leave them on. You can always disable them later when you measure performance.
