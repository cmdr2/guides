<!--
Based on Sascha Willems' How to Vulkan guide, licensed under CC BY-SA 4.0.
SPDX-License-Identifier: CC-BY-SA-4.0
-->

# Build a Vulkan renderer from scratch

!!! Note

	This is a rewrite of [Sascha Willems](https://www.saschawillems.de)' [How to Vulkan](https://www.howtovulkan.com/) guide, as a step-by-step walkthrough.

Vulkan is the low-level graphics API behind most modern games and engines, and it asks a lot of you before it draws anything. This guide walks you through all of it in order, from an empty folder to a small 3D application: three lit, textured Suzanne models that you can drag with the mouse, zoom into and switch between. No Vulkan experience is assumed.

Every step adds one piece of code to a single `main.cpp` and explains why it's there. Everything that runs on the CPU lives in that file. There is no engine, no scene graph and no class hierarchy. The only other piece of code is the shader in `assets/shader.slang`, which is compiled to SPIR-V when the application starts. Everything else is the build file, two small loaders, the model and the textures.

![The finished application](images/screenshot.png)

## What you need

* A Vulkan 1.3 capable GPU and driver
* The [LunarG Vulkan SDK](https://vulkan.lunarg.com/sdk/home) with the GLM, Volk, SDL3 and Vulkan Memory Allocator components. It also ships the Slang compiler and the validation layers, so install all of it.
* A C++20 compiler and CMake 3.20 or newer
* Git, to fetch the assets and the two loaders the code links against

The Slang compiler comes with the SDK. If CMake can't find SDL3, it fetches it for you.

## How this guide works

Go through the steps in order. [Step 0](00-scaffolding.md) creates the project folder: the build file, the loaders, the model and the textures, plus an empty `main.cpp`. [Step 1](01-project.md) takes the build file apart, runs it for the first time and switches the validation layers on. From step 2 on, each chapter adds a chunk of code to `main.cpp`, explains what it does and ends with a build command.

Type the code instead of copy-pasting it if you can. It's slower, but you'll notice the parts that are easy to get wrong, like `sType` values, offsets and the order of the arguments.

Don't worry if nothing appears on screen for the first few steps. Vulkan needs almost everything in place before it can show a single pixel. The application becomes visible in [step 10](10-render-loop.md), and that's also where most of the earlier work starts making sense.

!!! Tip

	If a step doesn't compile, compare it with the [finished main.cpp](https://github.com/SaschaWillems/HowToVulkan/blob/main/source/main.cpp). Compiler errors usually point at something that was added in the wrong spot.

!!! Note

	The guide adds globals in the step where they're first used. If you compare your file with the finished one at the end, a few declarations may sit in a different place. That doesn't change anything.

## License

The code is Copyright (c) [Sascha Willems](https://www.saschawillems.de), MIT licensed. This guide is derived from his [How to Vulkan](https://www.howtovulkan.com/) guide, which is licensed under CC BY-SA 4.0.
