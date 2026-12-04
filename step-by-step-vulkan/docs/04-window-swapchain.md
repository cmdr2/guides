<!--
Copyright (c) 2025-2026, Sascha Willems
SPDX-License-Identifier: CC-BY-SA-4.0
-->

# Step 4: Window and swapchain

Now we get something on screen, or at least the machinery for it. A window, a surface to draw into, a swapchain with its images and a depth image. There's still no render loop, so the window will only flash for a moment at the end of the step. That's expected.

Add these globals:

```cpp
VkSurfaceKHR surface{ VK_NULL_HANDLE };
VkSwapchainKHR swapchain{ VK_NULL_HANDLE };
std::vector<VkImage> swapchainImages;
std::vector<VkImageView> swapchainImageViews;
VkImage depthImage{ VK_NULL_HANDLE };
VmaAllocation depthImageAllocation{ VK_NULL_HANDLE };
VkImageView depthImageView{ VK_NULL_HANDLE };
glm::ivec2 windowSize{};
```

`windowSize` is used by the depth image, the viewport and the projection matrix. Keeping it around saves us from querying the window size over and over.

The code in this step goes inside `main`, after the VMA setup from step 3.

## Window and surface

Creating the window is a single SDL call:

```cpp
SDL_Window* window = SDL_CreateWindow("How to Vulkan", 1280u, 720u, SDL_WINDOW_VULKAN | SDL_WINDOW_RESIZABLE);
assert(window);
chk(SDL_Vulkan_CreateSurface(window, instance, nullptr, &surface));
chk(SDL_GetWindowSize(window, &windowSize.x, &windowSize.y));
```

`SDL_WINDOW_VULKAN` tells SDL the window will be used with Vulkan, so it creates the right native window handle. `SDL_WINDOW_RESIZABLE` lets the user resize it; we'll deal with the consequences in step 11.

The surface is the link between the window and Vulkan. Everything we present goes through it. Again, SDL hides the platform-specific part. On Windows this would create a `VkWin32SurfaceCreateInfoKHR`, on Wayland a `VkWaylandSurfaceCreateInfoKHR`, and so on.

We ask SDL for the actual window size right after creation. The requested 1280x720 is only a hint; the OS may give us something else because of DPI scaling or window decorations.

## Surface capabilities

Before creating the swapchain we need to know what the surface supports:

```cpp
VkSurfaceCapabilitiesKHR surfaceCaps{};
chk(vkGetPhysicalDeviceSurfaceCapabilitiesKHR(devices[deviceIndex], surface, &surfaceCaps));
VkExtent2D swapchainExtent{ surfaceCaps.currentExtent };
if (surfaceCaps.currentExtent.width == 0xFFFFFFFF) {
	swapchainExtent = { .width = static_cast<uint32_t>(windowSize.x), .height = static_cast<uint32_t>(windowSize.y) };
}
```

The `0xFFFFFFFF` check is for Wayland, where the surface size is determined by the window and the driver can't tell us a fixed extent. On Windows and X11 `currentExtent` is already the right size.

!!! Note

	We're keeping `surfaceCaps` around because we'll need it again when the swapchain is recreated on resize. Same for `swapchainCI` and `depthImageCI` later on.

## Creating the swapchain

A swapchain is a set of images owned by the presentation engine. We don't create the images ourselves; we ask the swapchain for them and render into whichever one it hands us. The create info is long but most of it is straightforward:

```cpp
const VkFormat imageFormat{ VK_FORMAT_B8G8R8A8_SRGB };
VkSwapchainCreateInfoKHR swapchainCI{
	.sType = VK_STRUCTURE_TYPE_SWAPCHAIN_CREATE_INFO_KHR,
	.surface = surface,
	.minImageCount = surfaceCaps.minImageCount,
	.imageFormat = imageFormat,
	.imageColorSpace = VK_COLORSPACE_SRGB_NONLINEAR_KHR,
	.imageExtent{ .width = swapchainExtent.width, .height = swapchainExtent.height },
	.imageArrayLayers = 1,
	.imageUsage = VK_IMAGE_USAGE_COLOR_ATTACHMENT_BIT,
	.preTransform = VK_SURFACE_TRANSFORM_IDENTITY_BIT_KHR,
	.compositeAlpha = VK_COMPOSITE_ALPHA_OPAQUE_BIT_KHR,
	.presentMode = VK_PRESENT_MODE_FIFO_KHR
};
chk(vkCreateSwapchainKHR(device, &swapchainCI, nullptr, &swapchain));
```

The format and color space combination `VK_FORMAT_B8G8R8A8_SRGB` with `VK_COLORSPACE_SRGB_NONLINEAR_KHR` is guaranteed to be supported on every Vulkan implementation. Other combinations are possible, but you'd have to check for them.

`minImageCount` comes from the surface capabilities because it differs between drivers. We're not asking for more images than the minimum. `VK_PRESENT_MODE_FIFO_KHR` is vsynced and also the only present mode guaranteed to exist everywhere.

`VK_IMAGE_USAGE_COLOR_ATTACHMENT_BIT` tells the driver we'll render directly into the swapchain images. That's the only usage we need here.

## Getting the images and views

The swapchain's images belong to the swapchain, so we query them instead of creating them:

```cpp
uint32_t imageCount{ 0 };
chk(vkGetSwapchainImagesKHR(device, swapchain, &imageCount, nullptr));
swapchainImages.resize(imageCount);
chk(vkGetSwapchainImagesKHR(device, swapchain, &imageCount, swapchainImages.data()));
swapchainImageViews.resize(imageCount);
for (auto i = 0; i < imageCount; i++) {
	VkImageViewCreateInfo viewCI{
		.sType = VK_STRUCTURE_TYPE_IMAGE_VIEW_CREATE_INFO,
		.image = swapchainImages[i],
		.viewType = VK_IMAGE_VIEW_TYPE_2D,
		.format = imageFormat,
		.subresourceRange{ .aspectMask = VK_IMAGE_ASPECT_COLOR_BIT, .levelCount = 1, .layerCount = 1 }
	};
	chk(vkCreateImageView(device, &viewCI, nullptr, &swapchainImageViews[i]));
}
```

Same two-call pattern as before. The number of images is at least `minImageCount`, but the driver is free to give us more.

We can't render to a `VkImage` directly in most places; we need a view. The view says how we want to interpret the image: 2D, the same format as the swapchain, and the color aspect. One view per image.

## The depth attachment

Our scene is three-dimensional, so without a depth buffer the triangles would be drawn in whatever order they arrive and the models would look wrong from most angles. We need a depth image.

First find a depth format the GPU supports:

```cpp
std::vector<VkFormat> depthFormatList{ VK_FORMAT_D32_SFLOAT_S8_UINT, VK_FORMAT_D24_UNORM_S8_UINT };
VkFormat depthFormat{ VK_FORMAT_UNDEFINED };
for (VkFormat& format : depthFormatList) {
	VkFormatProperties2 formatProperties{ .sType = VK_STRUCTURE_TYPE_FORMAT_PROPERTIES_2 };
	vkGetPhysicalDeviceFormatProperties2(devices[deviceIndex], format, &formatProperties);
	if (formatProperties.formatProperties.optimalTilingFeatures & VK_FORMAT_FEATURE_DEPTH_STENCIL_ATTACHMENT_BIT) {
		depthFormat = format;
		break;
	}
}
assert(depthFormat != VK_FORMAT_UNDEFINED);
```

The spec guarantees that at least one of these two formats works as a depth attachment. We prefer the 32-bit float one and fall back to the 24-bit one. The `S8_UINT` part is a stencil channel we don't use, but it comes along with both formats.

The depth image itself is a normal Vulkan image:

```cpp
VkImageCreateInfo depthImageCI{
	.sType = VK_STRUCTURE_TYPE_IMAGE_CREATE_INFO,
	.imageType = VK_IMAGE_TYPE_2D,
	.format = depthFormat,
	.extent{ .width = static_cast<uint32_t>(windowSize.x), .height = static_cast<uint32_t>(windowSize.y), .depth = 1 },
	.mipLevels = 1,
	.arrayLayers = 1,
	.samples = VK_SAMPLE_COUNT_1_BIT,
	.tiling = VK_IMAGE_TILING_OPTIMAL,
	.usage = VK_IMAGE_USAGE_DEPTH_STENCIL_ATTACHMENT_BIT,
	.initialLayout = VK_IMAGE_LAYOUT_UNDEFINED,
};
VmaAllocationCreateInfo allocCI{
	.flags = VMA_ALLOCATION_CREATE_DEDICATED_MEMORY_BIT,
	.usage = VMA_MEMORY_USAGE_AUTO
};
chk(vmaCreateImage(allocator, &depthImageCI, &allocCI, &depthImage, &depthImageAllocation, nullptr));
```

`VK_IMAGE_TILING_OPTIMAL` stores the texels in a layout the GPU likes. The tradeoff is that we can't read or write the image like a normal array of pixels from the CPU, which is fine because only the GPU touches the depth buffer.

`VMA_MEMORY_USAGE_AUTO` lets VMA pick the memory type. The `VMA_ALLOCATION_CREATE_DEDICATED_MEMORY_BIT` flag asks for a separate allocation, which is recommended for large images like this one.

Then create the view:

```cpp
VkImageViewCreateInfo depthViewCI{
	.sType = VK_STRUCTURE_TYPE_IMAGE_VIEW_CREATE_INFO,
	.image = depthImage,
	.viewType = VK_IMAGE_VIEW_TYPE_2D,
	.format = depthFormat,
	.subresourceRange{ .aspectMask = VK_IMAGE_ASPECT_DEPTH_BIT, .levelCount = 1, .layerCount = 1 }
};
chk(vkCreateImageView(device, &depthViewCI, nullptr, &depthImageView));
```

We only need one depth image, even though we have multiple frames in flight. The GPU only ever writes to it during a render pass, and two render passes don't overlap. Resources shared by the CPU and GPU are the ones that need to be duplicated.

!!! Tip

	The depth image is created at the window size, not at the swapchain extent. On most platforms those are the same. On Wayland, where the extent is determined by the compositor, the window size is what we want to match the viewport anyway.

## Build and run

```bash
cmake --build build --config Debug
```

Run it from the project folder. You might see a window appear briefly and disappear when `main` returns. Nothing is drawn yet, and the program doesn't wait for any input.

If you get a validation error about the surface or swapchain, check that the `surface` was created before you call `vkGetPhysicalDeviceSurfaceCapabilitiesKHR`, and that `devices[deviceIndex]` is the same physical device you used earlier. These are the usual copy-paste mistakes in this part.
