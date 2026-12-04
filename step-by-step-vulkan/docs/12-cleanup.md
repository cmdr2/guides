<!--
Copyright (c) 2025-2026, Sascha Willems
SPDX-License-Identifier: CC-BY-SA-4.0
-->

# Step 12: Cleaning up

The application works, so now we should leave the GPU in a clean state when it closes. Destroying Vulkan objects is as explicit as creating them. In theory the operating system cleans up when the process exits, but the validation layers will remind you about everything you forgot, and on some drivers an untidy exit hides real bugs.

Add this after the render loop, at the very end of `main`:

```cpp
	// Tear down
	chk(vkDeviceWaitIdle(device));
```

Waiting for the device to go idle is the first step. We're about to destroy objects that the GPU may still be using, and `vkDeviceWaitIdle` guarantees that all submitted work has finished.

Then destroy the per-frame synchronization objects and shader data buffers:

```cpp
	for (auto i = 0; i < maxFramesInFlight; i++) {
		vkDestroyFence(device, fences[i], nullptr);
		vkDestroySemaphore(device, imageAcquiredSemaphores[i], nullptr);
		vmaDestroyBuffer(allocator, shaderDataBuffers[i].buffer, shaderDataBuffers[i].allocation);
	}
	for (auto i = 0; i < renderCompleteSemaphores.size(); i++) {
		vkDestroySemaphore(device, renderCompleteSemaphores[i], nullptr);
	}
```

The render-complete semaphore count depends on the swapchain image count, which can change after a resize. That's why we loop over the vector's current size instead of `maxFramesInFlight`.

Next come the depth image and the swapchain image views:

```cpp
	vmaDestroyImage(allocator, depthImage, depthImageAllocation);
	vkDestroyImageView(device, depthImageView, nullptr);
	for (auto i = 0; i < swapchainImageViews.size(); i++) {
		vkDestroyImageView(device, swapchainImageViews[i], nullptr);
	}
```

The depth image and its view are separate objects, so both are destroyed. The swapchain images themselves are owned by the swapchain, so we only destroy our views.

Then the mesh buffer and textures:

```cpp
	vmaDestroyBuffer(allocator, vBuffer, vBufferAllocation);
	for (auto i = 0; i < textures.size(); i++) {
		vkDestroyImageView(device, textures[i].view, nullptr);
		vkDestroySampler(device, textures[i].sampler, nullptr);
		vmaDestroyImage(allocator, textures[i].image, textures[i].allocation);
	}
```

For each texture we destroy the view and the sampler, then the image through VMA. The order between these three doesn't matter much, as long as they're gone before the allocator and device.

Then the descriptor set layout, descriptor pool, pipeline layout, pipeline and swapchain:

```cpp
	vkDestroyDescriptorSetLayout(device, descriptorSetLayoutTex, nullptr);
	vkDestroyDescriptorPool(device, descriptorPool, nullptr);
	vkDestroyPipelineLayout(device, pipelineLayout, nullptr);
	vkDestroyPipeline(device, pipeline, nullptr);
	vkDestroySwapchainKHR(device, swapchain, nullptr);
```

The descriptor sets allocated from the pool are freed when the pool is destroyed, so there's no separate call for `descriptorSetTex`.

Then the surface, command pool and shader module:

```cpp
	vkDestroySurfaceKHR(instance, surface, nullptr);
	vkDestroyCommandPool(device, commandPool, nullptr);
	vkDestroyShaderModule(device, shaderModule, nullptr);
```

`vkDestroyCommandPool` frees all command buffers allocated from it, including the per-frame ones and the one-time upload buffers. The shader module could have been destroyed right after pipeline creation, but keeping it until here makes the order easier to follow.

Now the allocator, window and SDL:

```cpp
	vmaDestroyAllocator(allocator);
	SDL_DestroyWindow(window);
	SDL_QuitSubSystem(SDL_INIT_VIDEO);
	SDL_Quit();
```

The window has to outlive the surface and the swapchain, and it does in this order. `SDL_QuitSubSystem` and `SDL_Quit` shut down what we initialized at the start.

Finally the device and instance:

```cpp
	vkDestroyDevice(device, nullptr);
	vkDestroyInstance(instance, nullptr);
}
```

Order matters for these last few objects. The VMA allocator has to go before the device, because it may still free Vulkan objects. The device has to go before the instance. The instance should be destroyed last, after every instance-level object and every device. That way, if you have the validation layers enabled, they'll report any object you forgot to destroy instead of having it disappear with the instance.

!!! Tip

	If the validation layers report a leak at shutdown, run the application with them enabled and check the object handle in the message. It's usually an image view, a sampler or a fence that was left out of the cleanup. Add the missing destroy call and run again.

## The finished file

That's the whole application. Your `main.cpp` should now be roughly the same as the [finished main.cpp](https://github.com/SaschaWillems/HowToVulkan/blob/main/source/main.cpp), give or take a few comments and the order in which you added the globals. The shader should match the [original shader](https://github.com/SaschaWillems/HowToVulkan/blob/main/source/assets/shader.slang).

If something doesn't match, this is a good moment to diff your files against [main.cpp](https://github.com/SaschaWillems/HowToVulkan/blob/main/source/main.cpp) and the [original shader](https://github.com/SaschaWillems/HowToVulkan/blob/main/source/assets/shader.slang). That comparison is a useful safety net, but the point was to write the code yourself, so don't feel bad about small differences. The behavior is what matters.

## Where to go next

You now have a working Vulkan renderer with dynamic rendering, buffer device address, descriptor indexing and synchronization2. That's a solid base. Some things to try:

* Change the clear color or the light position and see how the lighting reacts.
* Draw more instances and load more textures. The descriptor indexing setup is already there.
* Move the camera with WASD instead of only zooming. The view matrix is the place to do it.
* Add a second pipeline with a different shader.
* Use a staging buffer for the mesh instead of host-visible VRAM, to see the difference.
* Turn on synchronization validation in the Vulkan Configurator and see if your changes introduce hazards.
* Capture a frame in RenderDoc and inspect the draw call, the bound resources and the image layouts.

For more information, the [Vulkan Documentation site](https://docs.vulkan.org/) combines the specification, guides and samples in one place. The [Vulkan Guide](https://docs.vulkan.org/guide/latest/) is a good next read, and the [Vulkan Samples](https://docs.vulkan.org/samples/latest/) show how to do compute, raytracing and other things this tutorial doesn't cover.
