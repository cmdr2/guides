<!--
Copyright (c) 2025-2026, Sascha Willems
SPDX-License-Identifier: CC-BY-SA-4.0
-->

# Step 6: Shader data and sync

The shader needs values that change every frame: the camera matrices, one matrix per model, the light position. The CPU writes them into a buffer and the GPU reads them back. With two frames in flight, the CPU can be writing the next frame while the GPU is still reading the current one, so a single buffer would get overwritten mid-read.

This step sets up the shader data buffers, the copies that keep those writes apart, and the synchronization objects that hold the CPU and the GPU in step. It also creates the command pool, which the texture upload in step 7 needs.

Add these globals near the top of the file:

```cpp
constexpr uint32_t maxFramesInFlight{ 2 };
uint32_t imageIndex{ 0 };
uint32_t frameIndex{ 0 };

struct ShaderData {
	glm::mat4 projection;
	glm::mat4 view;
	glm::mat4 model[3]; // We track 3 objects
	glm::vec4 lightPos{ 0.0f, -10.0f, 10.0f, 0.0f };
	uint32_t selected{ 1 };
} shaderData{};

struct ShaderDataBuffer {
	VmaAllocation allocation{ VK_NULL_HANDLE };
	VmaAllocationInfo allocationInfo{};
	VkBuffer buffer{ VK_NULL_HANDLE };
	VkDeviceAddress deviceAddress{};
};
std::array<ShaderDataBuffer, maxFramesInFlight> shaderDataBuffers;

std::array<VkCommandBuffer, maxFramesInFlight> commandBuffers;
std::array<VkFence, maxFramesInFlight> fences;
std::array<VkSemaphore, maxFramesInFlight> imageAcquiredSemaphores;
std::vector<VkSemaphore> renderCompleteSemaphores;
VkCommandPool commandPool{ VK_NULL_HANDLE };
```

That's a lot at once, but each group has a clear job: the shader data structs describe what we send to the GPU, the arrays are duplicated per frame in flight, and the sync objects keep the CPU and GPU from stepping on each other.

The code that creates these objects goes inside `main`, after the mesh buffer upload from step 5.

## Why two frames in flight

The CPU and GPU work in parallel. While the GPU is rendering frame *n*, the CPU can already prepare frame *n + 1*. To allow that, any resource that both sides touch has to exist more than once. If there were only one shader data buffer, the CPU would start overwriting the matrices while the GPU was still reading them.

`maxFramesInFlight` is how many frames can be in flight at the same time. One is recorded on the CPU while the other is executed on the GPU. They don't run at the same moment, they only sit at different stages of the same pipeline, so they need their own copies of anything the CPU writes. Two is the usual choice: enough to keep the GPU busy, not so many that input latency becomes noticeable. Every resource that's written by the CPU and read by the GPU gets `maxFramesInFlight` copies.

!!! Note

	Resources that only the GPU touches don't need copies. The depth image and the textures are good examples; the GPU only uses them during a single render pass, so one copy is enough.

## The data we send to the shader

`ShaderData` is the complete set of values that change per frame:

* `projection` and `view` are the camera matrices.
* `model[3]` holds one matrix per Suzanne instance.
* `lightPos` is the light position. The fourth component is padding to keep the struct aligned like a `vec4`.
* `selected` is the index of the model the user has selected. The shader uses it to brighten one instance.

The struct is copied to the GPU byte for byte, so the layout has to match the `ShaderData` struct in the shader exactly. The alignment pitfalls are explained in more detail [here](https://www.howtovulkan.com/#shader-data-buffers). For this particular struct, GLM's `mat4` and `vec4` are already 16-byte aligned, and the trailing `uint32_t` gets padded to the same alignment in both languages.

`ShaderDataBuffer` groups the VMA allocation, the allocation info (which contains the mapped pointer) and the device address for one copy of the data.

## Creating the per-frame buffers

The loop creates one buffer per frame:

```cpp
for (auto i = 0; i < maxFramesInFlight; i++) {
	VkBufferCreateInfo uBufferCI{
		.sType = VK_STRUCTURE_TYPE_BUFFER_CREATE_INFO,
		.size = sizeof(ShaderData),
		.usage = VK_BUFFER_USAGE_SHADER_DEVICE_ADDRESS_BIT
	};
	VmaAllocationCreateInfo uBufferAllocCI{
		.flags = VMA_ALLOCATION_CREATE_HOST_ACCESS_SEQUENTIAL_WRITE_BIT | VMA_ALLOCATION_CREATE_HOST_ACCESS_ALLOW_TRANSFER_INSTEAD_BIT | VMA_ALLOCATION_CREATE_MAPPED_BIT,
		.usage = VMA_MEMORY_USAGE_AUTO
	};
	chk(vmaCreateBuffer(allocator, &uBufferCI, &uBufferAllocCI, &shaderDataBuffers[i].buffer, &shaderDataBuffers[i].allocation, &shaderDataBuffers[i].allocationInfo));
	VkBufferDeviceAddressInfo uBufferBdaInfo{
		.sType = VK_STRUCTURE_TYPE_BUFFER_DEVICE_ADDRESS_INFO,
		.buffer = shaderDataBuffers[i].buffer
	};
	shaderDataBuffers[i].deviceAddress = vkGetBufferDeviceAddress(device, &uBufferBdaInfo);
}
```

These buffers are small: one `ShaderData` each, a few hundred bytes. They use the same allocation flags as the vertex buffer, so they're persistently mapped and writable from the CPU. They don't need to live in VRAM, but on modern systems they usually will.

The important part is `VK_BUFFER_USAGE_SHADER_DEVICE_ADDRESS_BIT`. It tells the driver we want to access this buffer by its device address. We ask for that address with `vkGetBufferDeviceAddress` and store it. Later, we'll push the address to the shader as a push constant.

!!! Tip

	Buffer device address is what lets us skip uniform buffer descriptors. In an older Vulkan application, each frame would need a `VkDescriptorBufferInfo` and a descriptor set update. Here we pass a single 64-bit address and the shader does the rest.

## Synchronization objects

We need three kinds of synchronization in this application:

* Fences, to tell the CPU when the GPU has finished with a frame.
* Semaphores, to order GPU operations around image acquisition and presentation.
* Pipeline barriers, to order operations inside a command buffer.

The barriers are recorded into command buffers later. Fences and semaphores are objects we create now:

```cpp
VkSemaphoreCreateInfo semaphoreCI{ .sType = VK_STRUCTURE_TYPE_SEMAPHORE_CREATE_INFO };
VkFenceCreateInfo fenceCI{ .sType = VK_STRUCTURE_TYPE_FENCE_CREATE_INFO, .flags = VK_FENCE_CREATE_SIGNALED_BIT };
for (auto i = 0; i < maxFramesInFlight; i++) {
	chk(vkCreateFence(device, &fenceCI, nullptr, &fences[i]));
	chk(vkCreateSemaphore(device, &semaphoreCI, nullptr, &imageAcquiredSemaphores[i]));
}
renderCompleteSemaphores.resize(swapchainImages.size());
for (auto& semaphore : renderCompleteSemaphores) {
	chk(vkCreateSemaphore(device, &semaphoreCI, nullptr, &semaphore));
}
```

The fences are created in the signaled state. Without `VK_FENCE_CREATE_SIGNALED_BIT`, the first `vkWaitForFences` in the render loop would wait forever, because nothing has been submitted yet to signal it.

We create one fence and one image-acquired semaphore per frame in flight. The render-complete semaphores are different: there's one per swapchain image, because presentation works per image, not per frame. There's a longer explanation in [Submit command buffer](https://www.howtovulkan.com/#submit-command-buffer). The short version is that presentation doesn't signal a semaphore when it's done with an image, so we match the semaphore to the image's lifetime instead of trying to reuse one semaphore across images.

## Command buffers and the pool

Everything the GPU does is recorded into a command buffer. It holds a list of commands that we fill in on the CPU: bind a pipeline, draw vertices, copy data into an image, insert a barrier. Filling the list is called recording, and it runs nothing. The GPU only sees the commands when the buffer is submitted to a queue, and then it executes them in the order they were recorded.

Recording is CPU work and can happen at any time. Execution starts only after submission. In the render loop we record a buffer while the GPU is still working on an earlier one.

A submitted buffer can't be recorded again until the GPU is done with it. That's why there is one per frame in flight, and why the fences from the previous section come first in the loop. They tell us when a buffer is free.

We use command buffers in two places. One per frame for the render loop, and a temporary one for one-off work like the texture upload in step 7.

Ours are all primary command buffers, the ones you submit to a queue directly. Secondary command buffers exist for work that several primary buffers share, which we don't have.

Command buffers are allocated from a pool:

```cpp
VkCommandPoolCreateInfo commandPoolCI{
	.sType = VK_STRUCTURE_TYPE_COMMAND_POOL_CREATE_INFO,
	.flags = VK_COMMAND_POOL_CREATE_RESET_COMMAND_BUFFER_BIT,
	.queueFamilyIndex = queueFamily
};
chk(vkCreateCommandPool(device, &commandPoolCI, nullptr, &commandPool));
VkCommandBufferAllocateInfo cbAllocCI{
	.sType = VK_STRUCTURE_TYPE_COMMAND_BUFFER_ALLOCATE_INFO,
	.commandPool = commandPool,
	.commandBufferCount = maxFramesInFlight
};
chk(vkAllocateCommandBuffers(device, &cbAllocCI, commandBuffers.data()));
```

We set `VK_COMMAND_POOL_CREATE_RESET_COMMAND_BUFFER_BIT` because the render loop resets and re-records each command buffer every frame. The queue family has to match the queue we'll submit to, which is our graphics queue.

The pool allocates `maxFramesInFlight` command buffers in one go, one per frame in flight.

!!! Info

	Command buffers don't need to be destroyed individually. Destroying the pool at the end frees all of them. The same is true for descriptor sets and their pool.

## Build check

Build and run. Nothing new is visible yet; the buffers and synchronization objects exist, but no commands have been recorded. If the program still exits without validation errors, you're ready for textures.
