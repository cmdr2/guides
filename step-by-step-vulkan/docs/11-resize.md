<!--
Copyright (c) 2025-2026, Sascha Willems
SPDX-License-Identifier: CC-BY-SA-4.0
-->

# Step 11: Resizing the window

The application works, but try resizing the window and it will get confused. The swapchain still has the old size, the viewport is still the old size, and the projection matrix still uses the old aspect ratio. We need to react to the resize event and rebuild the size-dependent resources.

## Catch the event

Add one more case to the event loop, after the key handling:

```cpp
		// Window resize
		if (event.type == SDL_EVENT_WINDOW_RESIZED) {
			updateSwapchain = true;
		}
```

Don't recreate anything here. The event can fire many times while the user drags the window edge, and doing Vulkan work inside the polling loop would make the window feel sluggish. Instead we set the flag and handle it once per frame, after the events have been processed.

Remember that `chkSwapchain` can also set `updateSwapchain` when `vkAcquireNextImageKHR` or `vkQueuePresentKHR` returns `VK_ERROR_OUT_OF_DATE_KHR`. The same flag covers both cases.

## Recreate the swapchain

Add this block at the end of the render loop, after the event polling and before the loop's closing brace:

```cpp
		if (updateSwapchain) {
			chk(SDL_GetWindowSize(window, &windowSize.x, &windowSize.y));
			updateSwapchain = false;
			chk(vkDeviceWaitIdle(device));
			chk(vkGetPhysicalDeviceSurfaceCapabilitiesKHR(devices[deviceIndex], surface, &surfaceCaps));
			swapchainCI.oldSwapchain = swapchain;
			swapchainCI.imageExtent = { .width = static_cast<uint32_t>(windowSize.x), .height = static_cast<uint32_t>(windowSize.y)};
			chk(vkCreateSwapchainKHR(device, &swapchainCI, nullptr, &swapchain));
```

The first two lines update our cached window size and clear the flag. Then `vkDeviceWaitIdle` waits until the GPU has finished everything. We're about to destroy and recreate resources that may still be in use, so this is required.

Next we query the surface capabilities again. The window size changed, and on some platforms the surface's supported extent or image count may have changed too.

The important new member is `oldSwapchain`. We set it to the current swapchain before creating the new one. This tells the driver that the old swapchain is being replaced and lets the presentation engine keep working with any images it still owns. Without it, you can get validation errors or a visible stall during the resize. We keep the old handle around until the new swapchain is fully set up.

We also update `imageExtent`. `swapchainCI` is the same structure we used in step 4, so the format, color space, present mode and usage flags carry over.

Now replace the image views:

```cpp
			for (auto i = 0; i < imageCount; i++) {
				vkDestroyImageView(device, swapchainImageViews[i], nullptr);
			}
			chk(vkGetSwapchainImagesKHR(device, swapchain, &imageCount, nullptr));
			swapchainImages.resize(imageCount);
			chk(vkGetSwapchainImagesKHR(device, swapchain, &imageCount, swapchainImages.data()));
			swapchainImageViews.resize(imageCount);
			for (auto i = 0; i < imageCount; i++) {
				VkImageViewCreateInfo viewCI{ .sType = VK_STRUCTURE_TYPE_IMAGE_VIEW_CREATE_INFO, .image = swapchainImages[i], .viewType = VK_IMAGE_VIEW_TYPE_2D, .format = imageFormat, .subresourceRange = {.aspectMask = VK_IMAGE_ASPECT_COLOR_BIT, .levelCount = 1, .layerCount = 1} };
				chk(vkCreateImageView(device, &viewCI, nullptr, &swapchainImageViews[i]));
			}
```

The image count can change after a resize, so we query it again rather than assuming it stayed the same. `swapchainImages` and `swapchainImageViews` are resized to match.

The render-complete semaphores are tied to the images, so they have to be recreated as well:

```cpp
			for (auto& semaphore : renderCompleteSemaphores) {
				vkDestroySemaphore(device, semaphore, nullptr);
			}
			renderCompleteSemaphores.resize(imageCount);
			for (auto& semaphore : renderCompleteSemaphores) {
				chk(vkCreateSemaphore(device, &semaphoreCI, nullptr, &semaphore));
			}
			vkDestroySwapchainKHR(device, swapchainCI.oldSwapchain, nullptr);
```

Only after the new swapchain and its semaphores are ready do we destroy the old swapchain. `swapchainCI.oldSwapchain` still holds the old handle because creating the new swapchain overwrote `swapchain` with the new one.

Finally, recreate the depth image at the new size:

```cpp
			vmaDestroyImage(allocator, depthImage, depthImageAllocation);
			vkDestroyImageView(device, depthImageView, nullptr);
			depthImageCI.extent = { .width = static_cast<uint32_t>(windowSize.x), .height = static_cast<uint32_t>(windowSize.y), .depth = 1 };
			VmaAllocationCreateInfo allocCI{ .flags = VMA_ALLOCATION_CREATE_DEDICATED_MEMORY_BIT, .usage = VMA_MEMORY_USAGE_AUTO };
			chk(vmaCreateImage(allocator, &depthImageCI, &allocCI, &depthImage, &depthImageAllocation, nullptr));
			VkImageViewCreateInfo viewCI{ .sType = VK_STRUCTURE_TYPE_IMAGE_VIEW_CREATE_INFO, .image = depthImage, .viewType = VK_IMAGE_VIEW_TYPE_2D, .format = depthFormat, .subresourceRange = {.aspectMask = VK_IMAGE_ASPECT_DEPTH_BIT, .levelCount = 1, .layerCount = 1 } };
			chk(vkCreateImageView(device, &viewCI, nullptr, &depthImageView));
		}
```

The depth image has to match the new render area. `depthImageCI` is the structure from step 4, so we only update its extent. The create info's format, tiling and usage are still valid. We use a fresh `VMA_ALLOCATION_CREATE_DEDICATED_MEMORY_BIT` allocation for the new image.

!!! Note

	The `allocCI` inside this block is a new local variable that shadows the one from step 4. That's intentional in the source; both are identical. If you find the shadowing confusing, give this one a different name. It doesn't change the behavior.

## What doesn't need recreating

The pipeline doesn't need to be touched. Viewport and scissor are dynamic state, so we set them in the command buffer every frame using the current `windowSize`. The projection matrix is also rebuilt every frame, so the aspect ratio updates automatically.

The descriptor set, textures, vertex buffer and shader data buffers also stay as they are. The swapchain and depth image are the only resources whose size depends on the window.

## Build and run

Build and run, then drag the window edge. The image should follow the window size without stretching, and the models should keep their proportions. You can keep rotating and zooming while resizing.

If the window goes black after a resize, check the order of operations:

* `vkDeviceWaitIdle` before destroying anything.
* `oldSwapchain` set before creating the new swapchain.
* Image views and render-complete semaphores recreated for the new image count.
* The depth image recreated at the new size.
* `surfaceCaps` queried again.

!!! Warning

	Minimizing the window can produce a zero-sized surface on some platforms. This sample doesn't special-case that, so the swapchain creation may fail while the window is minimized. Restore the window and the next resize event will rebuild it. A production application would skip rendering or wait until the size is non-zero.
