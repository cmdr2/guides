<!--
SPDX-License-Identifier: CC-BY-SA-4.0
-->

# Step 0: Scaffolding

The rest of this guide types into a single `main.cpp`, so before step 1 we need a folder where that file can be built and run. This step creates it from an empty directory: the CMake file, the third-party code the sample links against, and the assets it loads at runtime. We finish with an empty `main.cpp` and a build that fails on purpose at the link step.

## What you need

* A Vulkan 1.3 capable GPU and driver
* The [LunarG Vulkan SDK](https://vulkan.lunarg.com/sdk/home) with the GLM, Volk, SDL3 and Vulkan Memory Allocator components. It also ships the Slang compiler and the validation layers, so install all of it.
* A C++20 compiler and CMake 3.20 or newer
* Git, to fetch the assets and the two vendored loaders

The `VULKAN_SDK` environment variable has to point at your SDK install; the installer sets it for you on Windows. If CMake can't find SDL3, it downloads it during configure.

## 1. Create an empty folder

```bash
mkdir howtovulkan
cd howtovulkan
mkdir assets external
```

## 2. Write the build file

Create `CMakeLists.txt` in that folder and paste the file below. It's the one from the upstream sample, unmodified: it pulls Volk, VMA, Slang and (on Windows) GLM out of the SDK, fetches SDL3 when you don't have it, builds the bundled KTX loader as a static library, and adds a single C++ file to the executable.

```cmake
# Copyright (c) 2025-2026, Sascha Willems
# SPDX-License-Identifier: MIT

cmake_minimum_required(VERSION 3.20 FATAL_ERROR)
set(CMAKE_MODULE_PATH ${CMAKE_MODULE_PATH} "${CMAKE_SOURCE_DIR}/cmake")
include(FetchContent)
set(NAME HowToVulkan)
project(${NAME})

if (NOT IS_DIRECTORY $ENV{VULKAN_SDK})
    message(WARNING "Vulkan SDK not detected, if installed please set VULKAN_SDK env var or manually provide libraries")
else()
    message(STATUS "Found Vulkan SDK in $ENV{VULKAN_SDK}")
endif()

if(DEFINED ENV{VULKAN_SDK})
    list(APPEND CMAKE_PREFIX_PATH "$ENV{VULKAN_SDK}")
endif()

# SDL3, Volk, VMA, glm and Slang are taken from the SDK
include_directories(SYSTEM $ENV{VULKAN_SDK}/include)
# These are not part of the SDK
include_directories(external/tinyobj)
include_directories(external/ktx/include)
include_directories(external/ktx/other_include)

find_package (Vulkan REQUIRED)

if (NOT WIN32)
    FetchContent_Declare(GLM
        GIT_REPOSITORY https://github.com/g-truc/glm
        GIT_TAG 1.0
        GIT_SHALLOW ON
        EXCLUDE_FROM_ALL
        SYSTEM)
    FetchContent_MakeAvailable(GLM)

endif()

find_package(SDL3 CONFIG)

if(NOT SDL3_FOUND)
    message(STATUS "SDL3 not found, fetching")
    FetchContent_Declare(SDL3
        GIT_REPOSITORY https://github.com/libsdl-org/SDL
        GIT_TAG release-3.4.8)
    FetchContent_MakeAvailable(SDL3)
endif()

set(KTX_DIR ${CMAKE_CURRENT_SOURCE_DIR}/external/ktx)
set(KTX_SOURCES
    ${KTX_DIR}/lib/texture.c
    ${KTX_DIR}/lib/hashlist.c
    ${KTX_DIR}/lib/checkheader.c
    ${KTX_DIR}/lib/swap.c
    ${KTX_DIR}/lib/memstream.c
    ${KTX_DIR}/lib/filestream.c
    ${KTX_DIR}/lib/vkloader.c)
add_library(ktx STATIC ${KTX_SOURCES})

if (TARGET Vulkan::Vulkan)
    target_link_libraries(ktx PUBLIC Vulkan::Vulkan)
elseif (APPLE)
    target_link_libraries(ktx PUBLIC $ENV{VULKAN_SDK}/lib/libvulkan.dylib)
elseif (NOT WIN32)
    target_link_libraries(ktx PUBLIC $ENV{VULKAN_SDK}/lib/libvulkan.so)
endif()

find_library(Slang_LIBRARY NAMES slang slang-compiler HINTS "$ENV{VULKAN_SDK}/lib" REQUIRED)

if(WIN32)
    set(CMAKE_CXX_FLAGS "${CMAKE_CXX_FLAGS} -DVK_USE_PLATFORM_WIN32_KHR")
elseif(LINUX)
    set(CMAKE_CXX_FLAGS "${CMAKE_CXX_FLAGS} -DVK_USE_PLATFORM_WAYLAND_KHR")
endif()
set(CMAKE_CXX_FLAGS "${CMAKE_CXX_FLAGS} -DNOMINMAX -D_USE_MATH_DEFINES")
if(MSVC)
	SET(CMAKE_CXX_FLAGS "${CMAKE_CXX_FLAGS} /EHsc")
endif()
set(CMAKE_RUNTIME_OUTPUT_DIRECTORY "${CMAKE_BINARY_DIR}/bin/")

add_executable(${NAME} main.cpp assets/shader.slang)
target_compile_definitions(${NAME} PRIVATE VK_NO_PROTOTYPES)
if (WIN32)
    target_compile_definitions(${NAME} PRIVATE _CRT_SECURE_NO_WARNINGS)
endif()
set_target_properties(${NAME} PROPERTIES DEBUGGER_WORKING_DIRECTORY ${CMAKE_CURRENT_SOURCE_DIR})
target_compile_features(${NAME} PRIVATE cxx_std_20)
target_link_libraries(${NAME} PRIVATE SDL3::SDL3 ktx ${Slang_LIBRARY})
if (NOT WIN32)
    target_link_libraries(${NAME} PRIVATE glm::glm-header-only)
endif()

add_custom_command(TARGET ${NAME} POST_BUILD COMMAND "${CMAKE_COMMAND}" -E copy $<TARGET_FILE:SDL3::SDL3-shared> $<TARGET_FILE_DIR:${NAME}> VERBATIM)
```

Two things in there are easy to miss, and both matter later. `VK_NO_PROTOTYPES` keeps the Vulkan headers from declaring the entry points as normal imports, so absolutely nothing links against `vulkan-1.lib`; Volk loads them at runtime instead. And `DEBUGGER_WORKING_DIRECTORY` points the debugger at the project folder, which is what makes paths like `assets/suzanne.obj` resolve when you hit F5. [Step 1](01-project.md) takes the file apart line by line.

!!! Note

	The file is MIT licensed and comes from the [upstream sample](https://github.com/SaschaWillems/HowToVulkan/blob/main/source/CMakeLists.txt). Keep the copyright header intact if you copy it into your own project.

## 3. Copy the loaders and the assets

The KTX loader, tinyobjloader, the Suzanne model and its three textures are third-party or binary files. Don't type them; pull them from the upstream repository:

```bash
git clone --depth 1 https://github.com/SaschaWillems/HowToVulkan.git /tmp/HowToVulkan
cp -r /tmp/HowToVulkan/source/external/. external/
cp -r /tmp/HowToVulkan/source/assets/. assets/
```

On Windows, the same thing in PowerShell:

```powershell
git clone --depth 1 https://github.com/SaschaWillems/HowToVulkan.git $env:TEMP\HowToVulkan
Copy-Item -Recurse "$env:TEMP\HowToVulkan\source\external\*" external
Copy-Item -Recurse "$env:TEMP\HowToVulkan\source\assets\*" assets
```

`external/` now holds the KTX loader and tinyobjloader. `assets/` holds `shader.slang`, the model and the three KTX textures. Keep the clone around as your reference copy of the finished code: when a step doesn't behave, you can diff your `main.cpp` against `source/main.cpp` in it.

!!! Tip

	If you don't want to keep a clone around, you can also download the source folder as a zip from the [repository](https://github.com/SaschaWillems/HowToVulkan) and copy the same two paths out of it. The finished `main.cpp` and the shader are linked from the steps where they matter, so you don't have to keep a copy of them at all.

## 4. Start from an empty `main.cpp`

Create the file and leave it empty. In bash:

```bash
: > main.cpp
```

In PowerShell:

```powershell
New-Item main.cpp
```

Or just create it in your editor and type nothing into it.

## What you should have

```
howtovulkan/
  CMakeLists.txt
  main.cpp                 <- empty for now
  assets/
    shader.slang
    suzanne.mtl
    suzanne.obj
    suzanne0.ktx
    suzanne1.ktx
    suzanne2.ktx
  external/
    ktx/
    tinyobj/
```

!!! Warning

	Every command in this guide assumes you're in `howtovulkan/`. The application opens its assets with relative paths, so the working directory has to be the folder that contains `assets/`. Running the executable from `build/bin` will make it exit with an error, and the CMake file above already points the debugger at the right folder for you.

Next up is [step 1](01-project.md), which walks through the build file, generates the project and turns on the validation layers. The build will fail at the link step, because an empty source file has no `main` function yet. That's expected; [step 2](02-skeleton.md) fixes it.
