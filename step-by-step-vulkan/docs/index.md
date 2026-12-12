<!--
Based on Sascha Willems' How to Vulkan guide, licensed under CC BY-SA 4.0.
SPDX-License-Identifier: CC-BY-SA-4.0
-->

# Build a Vulkan renderer from scratch

!!! Note

	This guide is a rewrite of [Sascha Willems](https://www.saschawillems.de)' [How to Vulkan](https://www.howtovulkan.com/), turned into a step-by-step walkthrough.

Vulkan is the graphics API behind most modern games and engines. It needs a lot in place before it can draw anything: a window, a GPU connection, memory, shaders and a render loop. This guide builds all of it in order, starting from an empty folder.

The result is a small 3D application: three lit, textured Suzanne models that you can drag with the mouse, zoom into and switch between. No Vulkan experience is assumed.

## What you write

Each step adds one piece of code to a single `main.cpp` and explains why it is there. Every bit of code that runs on the CPU lives in that one file. There is no engine, no scene graph and no class hierarchy.

The only other code you write is the shader in `assets/shader.slang`, which is compiled to SPIR-V when the application starts. Everything else comes from outside the guide: the build file, two small loaders, the model and the textures. [Step 0](00-scaffolding.md) fetches them and leaves you with an empty `main.cpp`.

![The finished application](images/screenshot.png)

## Where the rules come from

The [Vulkan specification](https://registry.khronos.org/vulkan/specs/latest/html/vkspec.html) is the reference for how the API behaves. When a step says the API wants something, that is where it comes from. The finished `main.cpp` is in [Sascha's repository](https://github.com/SaschaWillems/HowToVulkan/blob/main/source/main.cpp), which is handy when a step won't compile.

## What you need

* A GPU and driver that support Vulkan 1.3
* The [LunarG Vulkan SDK](https://vulkan.lunarg.com/sdk/home) with the GLM, Volk, SDL3 and Vulkan Memory Allocator components. It also ships the Slang compiler and the validation layers, so install all of it.
* A C++20 compiler and CMake 3.20 or newer
* Git, to fetch the assets and the two loaders the code links against

The Slang compiler comes with the SDK. If CMake can't find SDL3, it fetches it for you.

## How this guide works

Go through the steps in order. [Step 0](00-scaffolding.md) creates the project folder: the build file, the loaders, the model, the textures and an empty `main.cpp`. [Step 1](01-project.md) takes the build file apart, builds it for the first time and switches the validation layers on. From step 2 on, each chapter adds a piece of `main.cpp`, explains what it does and ends with a build command.

Type the code instead of copying it if you can. It is slower, but you will notice the parts that are easy to get wrong, like `sType` values, offsets and the order of the arguments.

Use your favorite AI as much as you want alongside the guide. Ask it about anything that is unclear, or any doubt you have about how Vulkan works. A step is worth finishing only when you actually understand what the code does, and asking questions is a fast way to get there.

Nothing appears on screen for the first few steps, and that is expected. Vulkan needs almost everything in place before it can draw a pixel. The application shows up in [step 10](10-render-loop.md), and that is also where the earlier work starts to make sense.

!!! Tip

	If a step doesn't compile, compare it with the [finished main.cpp](https://github.com/SaschaWillems/HowToVulkan/blob/main/source/main.cpp). Compiler errors usually point at something that was added in the wrong place.

!!! Note

	The guide adds globals in the step where they are first used. If you compare your file with the finished one at the end, a few declarations may sit in a different place. That doesn't change anything.

## License

The code is Copyright (c) [Sascha Willems](https://www.saschawillems.de), MIT licensed. This guide is derived from his [How to Vulkan](https://www.howtovulkan.com/) guide, which is licensed under CC BY-SA 4.0.
