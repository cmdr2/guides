<!--
Copyright (c) 2025-2026, Sascha Willems
SPDX-License-Identifier: CC-BY-SA-4.0
-->

# Step 10: The render loop

This is the step where everything comes together. We're going to wait for the GPU, acquire a swapchain image, update the shader data, record a command buffer, submit it, present the image and poll for input. After this, the application finally shows something.

Add the camera state near the other globals:

```cpp
glm::vec3 camPos{ 0.0f, 0.0f, -6.0f };
glm::vec3 objectRotations[3]{};
```

`camPos` is the camera position. The models are at the origin, and a z of -6 puts the camera in front of them, looking down the positive z axis. `objectRotations` stores an x and y rotation for each of the three instances.

## The loop

Put this after the pipeline creation, at the end of `main`:

```cpp
// Render loop
uint64_t lastTime{ SDL_GetTicks() };
bool quit{ false };
while (!quit) {
```

`lastTime` is used to make the rotation and zoom speed independent of the frame rate. `quit` is set by the event handling at the bottom of the loop.

### Wait for the frame to be free

The first thing in the loop is waiting for the fence of the frame we're about to use:

```cpp
	// Sync
	chk(vkWaitForFences(device, 1, &fences[frameIndex], true, UINT64_MAX));
	chk(vkResetFences(device, 1, &fences[frameIndex]));
```

`vkWaitForFences` blocks the CPU until the GPU has finished all work submitted with that fence. That means the shader data buffer for this frame is no longer being read, and the command buffer is no longer in use. It's safe to overwrite both now.

We then reset the fence so it can be signaled again by the next submission. Forgetting the reset is a common bug: the next wait returns immediately because the fence is still signaled, and the CPU starts writing data the GPU is using.

### Acquire the next image

The swapchain owns its images. We ask it which one to render to this frame:

```cpp
	chkSwapchain(vkAcquireNextImageKHR(device, swapchain, UINT64_MAX, imageAcquiredSemaphores[frameIndex], VK_NULL_HANDLE, &imageIndex));
```

The returned `imageIndex` is not guaranteed to follow the frame index. It can jump around. That's why we have two indices: `frameIndex` for per-frame resources and `imageIndex` for per-image resources.

The semaphore is signaled when the image is actually available for rendering. We'll wait on it when we submit the command buffer. `UINT64_MAX` means we're prepared to wait indefinitely.

We use `chkSwapchain` instead of `chk` because this call can return `VK_ERROR_OUT_OF_DATE_KHR` when the window has been resized or the surface has changed. Our helper sets `updateSwapchain` instead of exiting. We'll act on that flag in the next step.

### Update the shader data

Now that the fence has passed, we can write the matrices for this frame:

```cpp
	// Update shader data
	shaderData.projection = glm::perspective(glm::radians(45.0f), (float)windowSize.x / (float)windowSize.y, 0.1f, 32.0f);
	shaderData.view = glm::translate(glm::mat4(1.0f), camPos);
	for (auto i = 0; i < 3; i++) {
		auto instancePos = glm::vec3((float)(i - 1) * 3.0f, 0.0f, 0.0f);
		shaderData.model[i] = glm::translate(glm::mat4(1.0f), instancePos) * glm::mat4_cast(glm::quat(objectRotations[i]));
	}
	memcpy(shaderDataBuffers[frameIndex].allocationInfo.pMappedData, &shaderData, sizeof(ShaderData));
```

The projection is a 45-degree field of view, with the aspect ratio taken from the window. The near and far planes are 0.1 and 32.0, which comfortably contains the models at the origin and the camera at z = -6.

The view matrix is just a translation by `camPos`. There's no rotation, so the camera always looks down the positive z axis.

The model matrices place the three instances at x = -3, 0 and 3. The cast from quaternion to matrix applies the rotations from the mouse. Order matters: the translation is applied after the rotation, so each model spins around its own center instead of orbiting the origin.

Finally, the whole `ShaderData` struct is copied into the current frame's mapped buffer. Because the buffer is persistently mapped and we waited on the fence, this is all we need to do.

### Record the command buffer

We reset the command buffer for this frame and start recording:

```cpp
	// Build command buffer
	auto cb = commandBuffers[frameIndex];
	chk(vkResetCommandBuffer(cb, 0));
	VkCommandBufferBeginInfo cbBI { .sType = VK_STRUCTURE_TYPE_COMMAND_BUFFER_BEGIN_INFO, .flags = VK_COMMAND_BUFFER_USAGE_ONE_TIME_SUBMIT_BIT };
	chk(vkBeginCommandBuffer(cb, &cbBI));
```

`VK_COMMAND_BUFFER_USAGE_ONE_TIME_SUBMIT_BIT` is a hint that we won't reuse this recording. We record it once and submit it once.

Before rendering, both attachments need to be in the right layout. We issue two barriers at once:

```cpp
	std::array<VkImageMemoryBarrier2, 2> outputBarriers{
		VkImageMemoryBarrier2{
			.sType = VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER_2,
			.srcStageMask = VK_PIPELINE_STAGE_2_COLOR_ATTACHMENT_OUTPUT_BIT,
			.srcAccessMask = 0,
			.dstStageMask = VK_PIPELINE_STAGE_2_COLOR_ATTACHMENT_OUTPUT_BIT,
			.dstAccessMask = VK_ACCESS_COLOR_ATTACHMENT_READ_BIT | VK_ACCESS_COLOR_ATTACHMENT_WRITE_BIT,
			.oldLayout = VK_IMAGE_LAYOUT_UNDEFINED,
			.newLayout = VK_IMAGE_LAYOUT_ATTACHMENT_OPTIMAL,
			.image = swapchainImages[imageIndex],
			.subresourceRange{.aspectMask = VK_IMAGE_ASPECT_COLOR_BIT, .levelCount = 1, .layerCount = 1 }
		},
		VkImageMemoryBarrier2{
			.sType = VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER_2,
			.srcStageMask = VK_PIPELINE_STAGE_2_LATE_FRAGMENT_TESTS_BIT,
			.srcAccessMask = VK_ACCESS_DEPTH_STENCIL_ATTACHMENT_WRITE_BIT,
			.dstStageMask = VK_PIPELINE_STAGE_2_EARLY_FRAGMENT_TESTS_BIT,
			.dstAccessMask = VK_ACCESS_DEPTH_STENCIL_ATTACHMENT_WRITE_BIT,
			.oldLayout = VK_IMAGE_LAYOUT_UNDEFINED,
			.newLayout = VK_IMAGE_LAYOUT_ATTACHMENT_OPTIMAL,
			.image = depthImage,
			.subresourceRange{.aspectMask = VK_IMAGE_ASPECT_DEPTH_BIT | VK_IMAGE_ASPECT_STENCIL_BIT, .levelCount = 1, .layerCount = 1 }
		}
	};
	VkDependencyInfo barrierDependencyInfo{ .sType = VK_STRUCTURE_TYPE_DEPENDENCY_INFO, .imageMemoryBarrierCount = 2, .pImageMemoryBarriers = outputBarriers.data() };
	vkCmdPipelineBarrier2(cb, &barrierDependencyInfo);
```

The first barrier moves the swapchain image from `UNDEFINED` to `ATTACHMENT_OPTIMAL`, which is the Vulkan 1.3 layout for any kind of attachment. We don't care about the image's previous contents, so `UNDEFINED` is fine.

The second barrier does the same for the depth image. The stage masks look a bit odd: the previous depth writes happened at the late fragment tests stage of the last frame, and the next depth reads and writes happen at the early fragment tests stage. The barrier makes sure the write from the previous frame is visible before the next frame tests depth against it.

Now describe the attachments:

```cpp
	VkRenderingAttachmentInfo colorAttachmentInfo{
		.sType = VK_STRUCTURE_TYPE_RENDERING_ATTACHMENT_INFO,
		.imageView = swapchainImageViews[imageIndex],
		.imageLayout = VK_IMAGE_LAYOUT_ATTACHMENT_OPTIMAL,
		.loadOp = VK_ATTACHMENT_LOAD_OP_CLEAR,
		.storeOp = VK_ATTACHMENT_STORE_OP_STORE,
		.clearValue{.color{ 0.0f, 0.0f, 0.0f, 1.0f }}
	};
	VkRenderingAttachmentInfo depthAttachmentInfo{
		.sType = VK_STRUCTURE_TYPE_RENDERING_ATTACHMENT_INFO,
		.imageView = depthImageView,
		.imageLayout = VK_IMAGE_LAYOUT_ATTACHMENT_OPTIMAL,
		.loadOp = VK_ATTACHMENT_LOAD_OP_CLEAR,
		.storeOp = VK_ATTACHMENT_STORE_OP_DONT_CARE,
		.clearValue = {.depthStencil = {1.0f, 0}}
	};
```

The color image is cleared to black at the start of the pass and stored at the end, because we still need it for presentation. The depth image is cleared to 1.0 and its contents after the pass don't matter, so `STORE_OP_DONT_CARE` is an optimization.

Then start the render pass:

```cpp
	VkRenderingInfo renderingInfo{
		.sType = VK_STRUCTURE_TYPE_RENDERING_INFO,
		.renderArea{.extent{.width = static_cast<uint32_t>(windowSize.x), .height = static_cast<uint32_t>(windowSize.y) }},
		.layerCount = 1,
		.colorAttachmentCount = 1,
		.pColorAttachments = &colorAttachmentInfo,
		.pDepthAttachment = &depthAttachmentInfo
	};
	vkCmdBeginRendering(cb, &renderingInfo);
```

Set the viewport and scissor to the whole window:

```cpp
	VkViewport vp{ .width = static_cast<float>(windowSize.x), .height = static_cast<float>(windowSize.y), .minDepth = 0.0f, .maxDepth = 1.0f};
	vkCmdSetViewport(cb, 0, 1, &vp);
	VkRect2D scissor{ .extent{ .width = static_cast<uint32_t>(windowSize.x), .height = static_cast<uint32_t>(windowSize.y) } };
	vkCmdSetScissor(cb, 0, 1, &scissor);
```

Bind everything the draw needs:

```cpp
	vkCmdBindPipeline(cb, VK_PIPELINE_BIND_POINT_GRAPHICS, pipeline);
	vkCmdBindDescriptorSets(cb, VK_PIPELINE_BIND_POINT_GRAPHICS, pipelineLayout, 0, 1, &descriptorSetTex, 0, nullptr);
	VkDeviceSize vOffset{ 0 };
	vkCmdBindVertexBuffers(cb, 0, 1, &vBuffer, &vOffset);
	vkCmdBindIndexBuffer(cb, vBuffer, vBufSize, VK_INDEX_TYPE_UINT16);
	vkCmdPushConstants(cb, pipelineLayout, VK_SHADER_STAGE_VERTEX_BIT, 0, sizeof(VkDeviceAddress), &shaderDataBuffers[frameIndex].deviceAddress);
```

The vertex buffer starts at offset 0. The index buffer is the same `VkBuffer`, but it starts at `vBufSize`, right after the vertex data. The push constant is the device address of this frame's shader data buffer. That's the pointer the shader will read when it accesses `shaderData->projection`.

The draw itself:

```cpp
	vkCmdDrawIndexed(cb, indexCount, 3, 0, 0, 0);
	vkCmdEndRendering(cb);
```

The arguments are index count, instance count, first index, vertex offset and first instance. We draw all indices, three instances. The instance indices 0, 1 and 2 arrive in the shader as `SV_VulkanInstanceID`, which picks the model matrix and the texture.

After rendering, the swapchain image has to move to a layout that the presentation engine understands:

```cpp
	VkImageMemoryBarrier2 barrierPresent{
		.sType = VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER_2,
		.srcStageMask = VK_PIPELINE_STAGE_2_COLOR_ATTACHMENT_OUTPUT_BIT,
		.srcAccessMask = VK_ACCESS_COLOR_ATTACHMENT_WRITE_BIT,
		.dstStageMask = VK_PIPELINE_STAGE_2_COLOR_ATTACHMENT_OUTPUT_BIT,
		.dstAccessMask = 0,
		.oldLayout = VK_IMAGE_LAYOUT_ATTACHMENT_OPTIMAL,
		.newLayout = VK_IMAGE_LAYOUT_PRESENT_SRC_KHR,
		.image = swapchainImages[imageIndex],
		.subresourceRange{.aspectMask = VK_IMAGE_ASPECT_COLOR_BIT, .levelCount = 1, .layerCount = 1 }
	};
	VkDependencyInfo barrierPresentDependencyInfo{ .sType = VK_STRUCTURE_TYPE_DEPENDENCY_INFO, .imageMemoryBarrierCount = 1, .pImageMemoryBarriers = &barrierPresent };
	vkCmdPipelineBarrier2(cb, &barrierPresentDependencyInfo);
	chk(vkEndCommandBuffer(cb));
```

We don't need a present barrier for the depth image. It's only used as an attachment, and the next frame's initial barrier discards its contents anyway.

### Submit the command buffer

Submission uses `vkQueueSubmit2`, the synchronization2 version of the classic submit call:

```cpp
	VkSemaphoreSubmitInfo waitSemaphoreInfo{ .sType = VK_STRUCTURE_TYPE_SEMAPHORE_SUBMIT_INFO, .semaphore = imageAcquiredSemaphores[frameIndex], .stageMask = VK_PIPELINE_STAGE_2_COLOR_ATTACHMENT_OUTPUT_BIT };
	VkCommandBufferSubmitInfo commandBufferSubmitInfo{ .sType = VK_STRUCTURE_TYPE_COMMAND_BUFFER_SUBMIT_INFO, .commandBuffer = cb };
	VkSemaphoreSubmitInfo signalSemaphoreInfo{ .sType = VK_STRUCTURE_TYPE_SEMAPHORE_SUBMIT_INFO, .semaphore = renderCompleteSemaphores[imageIndex], .stageMask = VK_PIPELINE_STAGE_2_COLOR_ATTACHMENT_OUTPUT_BIT };
	VkSubmitInfo2 submitInfo{
		.sType = VK_STRUCTURE_TYPE_SUBMIT_INFO_2,
		.waitSemaphoreInfoCount = 1,
		.pWaitSemaphoreInfos = &waitSemaphoreInfo,
		.commandBufferInfoCount = 1,
		.pCommandBufferInfos = &commandBufferSubmitInfo,
		.signalSemaphoreInfoCount = 1,
		.pSignalSemaphoreInfos = &signalSemaphoreInfo,
	};
	chk(vkQueueSubmit2(queue, 1, &submitInfo, fences[frameIndex]));
	frameIndex = (frameIndex + 1) % maxFramesInFlight;
```

The wait semaphore is the one that `vkAcquireNextImageKHR` signals when the image is available. The signal semaphore is consumed by presentation, so it won't show the image before rendering finishes.

Notice which indices we use. The wait semaphore belongs to the frame (`frameIndex`), because acquisition is part of the frame's work. The signal semaphore belongs to the image (`imageIndex`), because presentation happens per image. The reasoning is explained in more detail [here](https://www.howtovulkan.com/#submit-command-buffer).

The fence is the one we waited on at the top of the loop. It gets signaled when the submission completes, which is what allows the CPU to reuse this frame's resources on a later iteration.

### Present the image

```cpp
	VkPresentInfoKHR presentInfo{
		.sType = VK_STRUCTURE_TYPE_PRESENT_INFO_KHR,
		.waitSemaphoreCount = 1,
		.pWaitSemaphores = &renderCompleteSemaphores[imageIndex],
		.swapchainCount = 1,
		.pSwapchains = &swapchain,
		.pImageIndices = &imageIndex
	};
	chkSwapchain(vkQueuePresentKHR(queue, &presentInfo));
```

`vkQueuePresentKHR` hands the image back to the presentation engine. It waits on the render-complete semaphore, so the image is fully rendered before it can be displayed.

We use `chkSwapchain` here too, because presentation can also return `VK_ERROR_OUT_OF_DATE_KHR`.

### Poll input

The event loop is the last part of the frame:

```cpp
	// Event polling
	float elapsedTime{ (SDL_GetTicks() - lastTime) / 1000.0f };
	lastTime = SDL_GetTicks();
	for (SDL_Event event; SDL_PollEvent(&event);) {
		if (event.type == SDL_EVENT_QUIT) {
			quit = true;
			break;
		}
		if (event.type == SDL_EVENT_MOUSE_MOTION) {
			if (event.button.button == SDL_BUTTON_LEFT) {
				objectRotations[shaderData.selected].x -= (float)event.motion.yrel * elapsedTime;
				objectRotations[shaderData.selected].y += (float)event.motion.xrel * elapsedTime;
			}
		}
		if (event.type == SDL_EVENT_MOUSE_WHEEL) {
			camPos.z += (float)event.wheel.y * elapsedTime * 10.0f;
		}
		if (event.type == SDL_EVENT_KEY_DOWN) {
			if (event.key.key == SDLK_PLUS || event.key.key == SDLK_KP_PLUS) {
				shaderData.selected = (shaderData.selected < 2) ? shaderData.selected + 1 : 0;
			}
			if (event.key.key == SDLK_MINUS || event.key.key == SDLK_KP_MINUS) {
				shaderData.selected = (shaderData.selected > 0) ? shaderData.selected - 1 : 2;
			}
		}
	}
}
```

`SDL_GetTicks()` returns milliseconds, so dividing by 1000 gives seconds. Multiplying the mouse deltas by `elapsedTime` makes rotation and zoom feel the same regardless of frame rate.

Dragging with the left button rotates only the selected model. The mouse wheel moves the camera along z, which zooms in and out. Plus and minus change `shaderData.selected`, wrapping around at the ends.

The events are processed after presentation, so changes take effect on the next frame. That's normal. You won't notice a one-frame delay at 60 frames per second.

!!! Warning

	Don't resize the window yet. We're not handling `SDL_EVENT_WINDOW_RESIZED` or the `updateSwapchain` flag in this step. If the swapchain goes out of date, the application will keep trying to use it and may render nothing or crash. Resizing is the next step.

## Build and run

```bash
cmake --build build --config Debug
```

Run it from the project folder. You should now see three Suzannes, lit from above and textured with the three KTX textures. Drag with the left mouse button to rotate the selected one, use the wheel to zoom, and press plus or minus to select a different model. The selected model is brighter because of the `Factor` value in the shader.

If the screen is black, work backwards through the frame:

* Did `vkAcquireNextImageKHR` succeed and return a valid `imageIndex`?
* Is the command buffer actually submitted, with the fence signaling?
* Does the pipeline use the right attachment formats?
* Is the draw call inside the render pass?
* Do the vertex attribute locations match `VSInput`?
* Does the shader data buffer address match what the shader expects?

The validation layers will usually point at the first of these that's wrong. RenderDoc is the next best tool; capture a frame and look at the draw call, the bound pipeline and the attachment contents.
