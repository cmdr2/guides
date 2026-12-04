<!--
Copyright (c) 2025-2026, Sascha Willems
SPDX-License-Identifier: CC-BY-SA-4.0
-->

# Step 2: Skeleton and helpers

Open the empty `main.cpp` and add the includes first. Most of these are libraries, but two lines are special: `VOLK_IMPLEMENTATION` and `VMA_IMPLEMENTATION` pull the actual implementations into this file. Without them you'd get linker errors for every Volk and VMA function.

```cpp
/* Copyright (c) 2025-2026, Sascha Willems
 * SPDX-License-Identifier: MIT
 */

#define VOLK_IMPLEMENTATION
#include <vulkan/vulkan.h>
#include <volk/volk.h>
#include <SDL3/SDL.h>
#include <SDL3/SDL_vulkan.h>
#include <vector>
#include <array>
#include <string>
#include <iostream>
#include <filesystem>
#include <cassert>
#include <cstring>
#include <cstddef>
#define VMA_IMPLEMENTATION
#include <vma/vk_mem_alloc.h>
#define GLM_FORCE_RADIANS
#define GLM_FORCE_DEPTH_ZERO_TO_ONE
#include <glm/glm.hpp>
#include <glm/gtc/matrix_transform.hpp>
#include <glm/gtc/quaternion.hpp>
#include "slang/slang.h"
#include "slang/slang-com-ptr.h"
#include <ktx.h>
#include <ktxvulkan.h>
#define TINYOBJLOADER_IMPLEMENTATION
#include <tiny_obj_loader.h>
```

The two GLM defines are easy to miss. `GLM_FORCE_RADIANS` makes GLM's rotation functions take radians instead of degrees. We pass `glm::radians(45.0f)` to `glm::perspective` and build the model rotations from quaternions, so everything stays in radians. `GLM_FORCE_DEPTH_ZERO_TO_ONE` changes the projection matrix to produce depth values between 0 and 1 instead of -1 and 1. Vulkan's clip space uses 0 to 1, so without this define the depth buffer and the projection would not agree, and models would disappear or z-fight.

The include order matters a little. `volk.h` has to come after `vulkan.h`, and the implementation define has to come before both. Same for VMA. The tinyobjloader implementation define has to come before the header as well. The three standard headers near the bottom are for `assert`, `memcpy` and `offsetof`. The reference source gets them through other headers, but including them explicitly avoids compiler-specific surprises.

## The first global

We need one piece of global state before the helper functions:

```cpp
bool updateSwapchain{ false };
```

It starts out `false` and gets set to `true` when the swapchain needs to be recreated, either because the window was resized or because the surface told us it's out of date. We'll use it much later, in the render loop, but the error checking function below needs it now.

!!! Note

	All the other globals will be added in the step where they're used. Keeping them next to the relevant code while writing makes the file easier to follow; the final layout is the same either way.

## Error checking

Vulkan functions return a `VkResult`. Checking every one of them by hand gets old quickly, so we use a small helper that prints the error and exits:

```cpp
static inline void chk(VkResult result) {
	if (result != VK_SUCCESS) {
		std::cerr << "Vulkan call returned an error (" << result << ")\n";
		exit(result);
	}
}
```

Some Vulkan calls can return a positive value that still means success, so `chkSwapchain` only treats negative values as errors. There's one negative value we don't want to exit on: `VK_ERROR_OUT_OF_DATE_KHR`. That one just means the swapchain needs to be recreated, so we set our flag and return:

```cpp
static inline void chkSwapchain(VkResult result) {
	if (result < VK_SUCCESS) {
		if (result == VK_ERROR_OUT_OF_DATE_KHR) {
			updateSwapchain = true;
			return;
		}
		std::cerr << "Vulkan call returned an error (" << result << ")\n";
		exit(result);
	}
}
```

The third overload is for SDL and other functions that return a `bool`:

```cpp
static inline void chk(bool result) {
	if (!result) {
		std::cerr << "Call returned an error\n";
		exit(result);
	}
}
```

C++ will pick the right overload based on the return type. Having all three means we can wrap almost every call in `chk(...)` without thinking about it.

## Starting main

Now the entry point. The first thing it does is make sure we're running from the right directory. Every asset path in the program is relative, so this saves a confusing "file not found" later:

```cpp
int main(int argc, char* argv[])
{
	// Make sure asset folder is present from the current working directory
	if (!std::filesystem::is_directory("assets")) {
		std::cerr << "Could not locate assets folder from current working directory\n";
		exit(-1);
	}
```

Then we start SDL and Volk:

```cpp
	chk(SDL_Init(SDL_INIT_VIDEO));
	chk(SDL_Vulkan_LoadLibrary(NULL));
	volkInitialize();
```

`SDL_Init` sets up the video subsystem, which we need for the window. `SDL_Vulkan_LoadLibrary(NULL)` loads the Vulkan loader; passing `NULL` lets SDL pick the default library. After that, `volkInitialize()` loads the global Vulkan functions, the ones that exist before we have an instance or device.

!!! Info

	Volk loads Vulkan functions in two stages. The first stage happens here and gives us functions like `vkCreateInstance`. The second stage happens after instance creation with `volkLoadInstance`, which loads the rest of the functions through `vkGetInstanceProcAddr`. This is why we don't link against the Vulkan loader directly.

For now, that's the whole program. Close `main` with a brace:

```cpp
	return 0;
}
```

## Build it

```bash
cmake --build build --config Debug
```

Run the executable from the project folder. It should start and exit right away, without opening a window or printing anything. That's the correct result: we've initialized the library, but haven't created a single Vulkan object yet.

!!! Tip

	If the program prints `Could not locate assets folder from current working directory`, run it from the project folder. If you're launching from an IDE, check that the working directory is set to the folder containing `assets`, not to `build/bin`.
