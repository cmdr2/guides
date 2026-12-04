<!--
Copyright (c) 2025-2026, Sascha Willems
SPDX-License-Identifier: CC-BY-SA-4.0
-->

# Step 7: Textures and descriptors

We have geometry, but it's still untextured. Loading textures in Vulkan is more involved than loading a buffer. Images use an optimal tiling layout that we can't produce on the CPU, so we have to copy the data through a temporary buffer and let the GPU do the conversion. We also need samplers and, since images can't use buffer device address, a descriptor set.

Add these globals:

```cpp
struct Texture {
	VmaAllocation allocation{ VK_NULL_HANDLE };
	VkImage image{ VK_NULL_HANDLE };
	VkImageView view{ VK_NULL_HANDLE };
	VkSampler sampler{ VK_NULL_HANDLE };
};
std::array<Texture, 3> textures{};
VkDescriptorPool descriptorPool{ VK_NULL_HANDLE };
VkDescriptorSetLayout descriptorSetLayoutTex{ VK_NULL_HANDLE };
VkDescriptorSet descriptorSetTex{ VK_NULL_HANDLE };
```

The array has three entries because we have three textures: `suzanne0.ktx`, `suzanne1.ktx` and `suzanne2.ktx`. Grouping the VMA allocation, image, view and sampler in one struct keeps the cleanup code readable later.

The texture loop goes inside `main`, after the command pool from step 6. The descriptor code follows the loop.

## Loading a KTX file

KTX is a container format from Khronos. Unlike a PNG or JPEG, it stores the image in a GPU-ready layout, including mip levels. That means we can upload it without decoding or resizing anything. There's more on why KTX is a good fit [here](https://www.howtovulkan.com/#loading-textures).

The whole texture setup happens in a loop over the three files:

```cpp
std::vector<VkDescriptorImageInfo> textureDescriptors{};
for (auto i = 0; i < textures.size(); i++) {
	ktxTexture* ktxTexture{ nullptr };
	std::string filename = "assets/suzanne" + std::to_string(i) + ".ktx";
	ktxTexture_CreateFromNamedFile(filename.c_str(), KTX_TEXTURE_CREATE_LOAD_IMAGE_DATA_BIT, &ktxTexture);
```

`KTX_TEXTURE_CREATE_LOAD_IMAGE_DATA_BIT` tells the loader to keep the pixel data in memory. We'll need it for the copy in a moment.

## Creating the image

The image is created the same way as the depth image, with a different format and usage:

```cpp
	VkImageCreateInfo texImgCI{
		.sType = VK_STRUCTURE_TYPE_IMAGE_CREATE_INFO,
		.imageType = VK_IMAGE_TYPE_2D,
		.format = ktxTexture_GetVkFormat(ktxTexture),
		.extent = { .width = ktxTexture->baseWidth, .height = ktxTexture->baseHeight, .depth = 1 },
		.mipLevels = ktxTexture->numLevels,
		.arrayLayers = 1,
		.samples = VK_SAMPLE_COUNT_1_BIT,
		.tiling = VK_IMAGE_TILING_OPTIMAL,
		.usage = VK_IMAGE_USAGE_TRANSFER_DST_BIT | VK_IMAGE_USAGE_SAMPLED_BIT,
		.initialLayout = VK_IMAGE_LAYOUT_UNDEFINED
	};
	VmaAllocationCreateInfo texImageAllocCI{ .usage = VMA_MEMORY_USAGE_AUTO };
	chk(vmaCreateImage(allocator, &texImgCI, &texImageAllocCI, &textures[i].image, &textures[i].allocation, nullptr));
```

`ktxTexture_GetVkFormat` returns the Vulkan format stored in the file. `baseWidth` and `baseHeight` are the dimensions of mip level 0. `numLevels` is the number of mip levels in the file, which can be more than one.

The usage flags are the important part. `VK_IMAGE_USAGE_TRANSFER_DST_BIT` means we'll copy data into the image. `VK_IMAGE_USAGE_SAMPLED_BIT` means we'll read it in a shader. The image starts in `VK_IMAGE_LAYOUT_UNDEFINED` because it has no useful contents yet.

The view covers all mip levels:

```cpp
	VkImageViewCreateInfo texViewCI{
		.sType = VK_STRUCTURE_TYPE_IMAGE_VIEW_CREATE_INFO,
		.image = textures[i].image,
		.viewType = VK_IMAGE_VIEW_TYPE_2D,
		.format = texImgCI.format,
		.subresourceRange = { .aspectMask = VK_IMAGE_ASPECT_COLOR_BIT, .levelCount = ktxTexture->numLevels, .layerCount = 1 }
	};
	chk(vkCreateImageView(device, &texViewCI, nullptr, &textures[i].view));
```

`levelCount` is the full mip chain, not just 1. If we only sampled the base level, the lower mip levels would still exist but the sampler wouldn't see them.

## Getting the data into the image

We can't `memcpy` into an optimally tiled image. Instead we create a temporary buffer, copy the KTX data into it, and issue commands that copy the buffer into the image:

```cpp
	VkBuffer imgSrcBuffer{};
	VmaAllocation imgSrcAllocation{};
	VkBufferCreateInfo imgSrcBufferCI{
		.sType = VK_STRUCTURE_TYPE_BUFFER_CREATE_INFO,
		.size = (uint32_t)ktxTexture->dataSize,
		.usage = VK_BUFFER_USAGE_TRANSFER_SRC_BIT
	};
	VmaAllocationCreateInfo imgSrcAllocCI{
		.flags = VMA_ALLOCATION_CREATE_HOST_ACCESS_SEQUENTIAL_WRITE_BIT | VMA_ALLOCATION_CREATE_MAPPED_BIT,
		.usage = VMA_MEMORY_USAGE_AUTO
	};
	VmaAllocationInfo imgSrcAllocInfo{};
	chk(vmaCreateBuffer(allocator, &imgSrcBufferCI, &imgSrcAllocCI, &imgSrcBuffer, &imgSrcAllocation, &imgSrcAllocInfo));
	memcpy(imgSrcAllocInfo.pMappedData, ktxTexture->pData, ktxTexture->dataSize);
```

The buffer only needs `VK_BUFFER_USAGE_TRANSFER_SRC_BIT`. It's short-lived; we destroy it after the upload.

Copying from the buffer to the image happens on the GPU timeline, so we need a command buffer. This is a one-time upload, so we create a separate command buffer and a fence and throw both away afterwards:

```cpp
	VkFenceCreateInfo fenceOneTimeCI{ .sType = VK_STRUCTURE_TYPE_FENCE_CREATE_INFO };
	VkFence fenceOneTime{};
	chk(vkCreateFence(device, &fenceOneTimeCI, nullptr, &fenceOneTime));
	VkCommandBuffer cbOneTime{};
	VkCommandBufferAllocateInfo cbOneTimeAI{ .sType = VK_STRUCTURE_TYPE_COMMAND_BUFFER_ALLOCATE_INFO, .commandPool = commandPool, .commandBufferCount = 1 };
	chk(vkAllocateCommandBuffers(device, &cbOneTimeAI, &cbOneTime));
	VkCommandBufferBeginInfo cbOneTimeBI{ .sType = VK_STRUCTURE_TYPE_COMMAND_BUFFER_BEGIN_INFO, .flags = VK_COMMAND_BUFFER_USAGE_ONE_TIME_SUBMIT_BIT };
	chk(vkBeginCommandBuffer(cbOneTime, &cbOneTimeBI));
```

This uses `commandPool`, which we created in the previous step. If you're following along out of order, add the command pool code from step 6 first. It only needs the queue family, so it's easy to move up. The final order in `main.cpp` is command pool first, then textures.

## Layout transitions and the copy

An image has a layout that says how it's currently being used. Before we can write to it, we transition it from `UNDEFINED` to `TRANSFER_DST_OPTIMAL`:

```cpp
	VkImageMemoryBarrier2 barrierTexImage{
		.sType = VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER_2,
		.srcStageMask = VK_PIPELINE_STAGE_2_NONE,
		.srcAccessMask = VK_ACCESS_2_NONE,
		.dstStageMask = VK_PIPELINE_STAGE_2_TRANSFER_BIT,
		.dstAccessMask = VK_ACCESS_2_TRANSFER_WRITE_BIT,
		.oldLayout = VK_IMAGE_LAYOUT_UNDEFINED,
		.newLayout = VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL,
		.image = textures[i].image,
		.subresourceRange = { .aspectMask = VK_IMAGE_ASPECT_COLOR_BIT, .levelCount = ktxTexture->numLevels, .layerCount = 1 }
	};
	VkDependencyInfo barrierTexInfo{ .sType = VK_STRUCTURE_TYPE_DEPENDENCY_INFO, .imageMemoryBarrierCount = 1, .pImageMemoryBarriers = &barrierTexImage };
	vkCmdPipelineBarrier2(cbOneTime, &barrierTexInfo);
```

The `srcStageMask` is `NONE` because nothing has touched the image before. `dstStageMask` is `TRANSFER` and `dstAccessMask` is `TRANSFER_WRITE`, which makes the image writable by the copy command that follows.

KTX stores all mip levels one after another in the same data blob. We need one copy region per mip level, with the correct offset and size:

```cpp
	std::vector<VkBufferImageCopy> copyRegions{};
	for (auto j = 0; j < ktxTexture->numLevels; j++) {
		ktx_size_t mipOffset{ 0 };
		ktxTexture_GetImageOffset(ktxTexture, j, 0, 0, &mipOffset);
		copyRegions.push_back({
			.bufferOffset = mipOffset,
			.imageSubresource{ .aspectMask = VK_IMAGE_ASPECT_COLOR_BIT, .mipLevel = (uint32_t)j, .layerCount = 1 },
			.imageExtent{ .width = ktxTexture->baseWidth >> j, .height = ktxTexture->baseHeight >> j, .depth = 1 },
		});
	}
	vkCmdCopyBufferToImage(cbOneTime, imgSrcBuffer, textures[i].image, VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL, static_cast<uint32_t>(copyRegions.size()), copyRegions.data());
```

`ktxTexture_GetImageOffset` gives us the byte offset of each mip level in `ktxTexture->pData`. The width and height of mip level `j` are the base dimensions shifted right by `j`, which is how mip chains shrink. A return value of `KTX_SUCCESS` is implied for a valid file, so we don't check it here.

After the copy, the image is in the transfer layout. We need to transition it again, this time to a layout that the fragment shader can read:

```cpp
	VkImageMemoryBarrier2 barrierTexRead{
		.sType = VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER_2,
		.srcStageMask = VK_PIPELINE_STAGE_TRANSFER_BIT,
		.srcAccessMask = VK_ACCESS_TRANSFER_WRITE_BIT,
		.dstStageMask = VK_PIPELINE_STAGE_FRAGMENT_SHADER_BIT,
		.dstAccessMask = VK_ACCESS_SHADER_READ_BIT,
		.oldLayout = VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL,
		.newLayout = VK_IMAGE_LAYOUT_READ_ONLY_OPTIMAL,
		.image = textures[i].image,
		.subresourceRange = { .aspectMask = VK_IMAGE_ASPECT_COLOR_BIT, .levelCount = ktxTexture->numLevels, .layerCount = 1 }
	};
	barrierTexInfo.pImageMemoryBarriers = &barrierTexRead;
	vkCmdPipelineBarrier2(cbOneTime, &barrierTexInfo);
```

`VK_IMAGE_LAYOUT_READ_ONLY_OPTIMAL` is the 1.3 layout for resources that are only read. The barrier waits for the transfer writes and makes them visible to the fragment shader.

Then we end, submit and wait:

```cpp
	chk(vkEndCommandBuffer(cbOneTime));
	VkCommandBufferSubmitInfo cbOneTimeSubmitInfo{ .sType = VK_STRUCTURE_TYPE_COMMAND_BUFFER_SUBMIT_INFO, .commandBuffer = cbOneTime };
	VkSubmitInfo2 oneTimeSI{ .sType = VK_STRUCTURE_TYPE_SUBMIT_INFO_2, .commandBufferInfoCount = 1, .pCommandBufferInfos = &cbOneTimeSubmitInfo };
	chk(vkQueueSubmit2(queue, 1, &oneTimeSI, fenceOneTime));
	chk(vkWaitForFences(device, 1, &fenceOneTime, VK_TRUE, UINT64_MAX));
	vkDestroyFence(device, fenceOneTime, nullptr);
	vmaDestroyBuffer(allocator, imgSrcBuffer, imgSrcAllocation);
```

Waiting on the CPU right after submitting is fine for a one-time upload. It's not something you'd do every frame. The staging buffer is destroyed because the image now has its own copy of the data.

## The sampler

A sampler defines how the shader reads the image: filtering, mip mapping and anisotropy. We want smooth linear filtering and all mip levels:

```cpp
	VkSamplerCreateInfo samplerCI{
		.sType = VK_STRUCTURE_TYPE_SAMPLER_CREATE_INFO,
		.magFilter = VK_FILTER_LINEAR,
		.minFilter = VK_FILTER_LINEAR,
		.mipmapMode = VK_SAMPLER_MIPMAP_MODE_LINEAR,
		.anisotropyEnable = VK_TRUE,
		.maxAnisotropy = 8.0f,
		.maxLod = (float)ktxTexture->numLevels,
	};
	chk(vkCreateSampler(device, &samplerCI, nullptr, &textures[i].sampler));
	ktxTexture_Destroy(ktxTexture);
	textureDescriptors.push_back({ .sampler = textures[i].sampler, .imageView = textures[i].view, .imageLayout = VK_IMAGE_LAYOUT_READ_ONLY_OPTIMAL });
}
```

The `maxLod` should ideally be `numLevels - 1`, but using `numLevels` is harmless: the sampler clamps to the available levels. Anisotropy needs the sampler feature we enabled at device creation.

We also destroy the KTX object, since everything is on the GPU now, and store the descriptor information for the last part of this step.

## Descriptor set layout

Images can't be accessed through buffer device address, so we need descriptors. Since we have several textures, we use descriptor indexing and put them all in one binding. The shader indexes into that array directly:

```cpp
VkDescriptorBindingFlags descVariableFlag{ VK_DESCRIPTOR_BINDING_VARIABLE_DESCRIPTOR_COUNT_BIT };
VkDescriptorSetLayoutBindingFlagsCreateInfo descBindingFlags{
	.sType = VK_STRUCTURE_TYPE_DESCRIPTOR_SET_LAYOUT_BINDING_FLAGS_CREATE_INFO,
	.bindingCount = 1,
	.pBindingFlags = &descVariableFlag
};
VkDescriptorSetLayoutBinding descLayoutBindingTex{
	.descriptorType = VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER,
	.descriptorCount = static_cast<uint32_t>(textures.size()),
	.stageFlags = VK_SHADER_STAGE_FRAGMENT_BIT
};
VkDescriptorSetLayoutCreateInfo descLayoutTexCI{
	.sType = VK_STRUCTURE_TYPE_DESCRIPTOR_SET_LAYOUT_CREATE_INFO,
	.pNext = &descBindingFlags,
	.bindingCount = 1,
	.pBindings = &descLayoutBindingTex
};
chk(vkCreateDescriptorSetLayout(device, &descLayoutTexCI, nullptr, &descriptorSetLayoutTex));
```

The layout has a single binding. Its type is `VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER`, which combines an image and a sampler in one descriptor. The `VK_DESCRIPTOR_BINDING_VARIABLE_DESCRIPTOR_COUNT_BIT` flag is what makes the count variable at allocation time. This is the "bindless" setup: three descriptors today, potentially hundreds later, without changing the layout.

## Pool and descriptor set

Descriptors are allocated from a pool, just like command buffers come from a command pool:

```cpp
VkDescriptorPoolSize poolSize{
	.type = VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER,
	.descriptorCount = static_cast<uint32_t>(textures.size())
};
VkDescriptorPoolCreateInfo descPoolCI{
	.sType = VK_STRUCTURE_TYPE_DESCRIPTOR_POOL_CREATE_INFO,
	.maxSets = 1,
	.poolSizeCount = 1,
	.pPoolSizes = &poolSize
};
chk(vkCreateDescriptorPool(device, &descPoolCI, nullptr, &descriptorPool));
```

`maxSets` is 1 because we only need one descriptor set. The pool size is the number of descriptors, not the number of sets.

Because the binding has a variable count, the allocation needs to say how many descriptors it actually wants:

```cpp
uint32_t variableDescCount{ static_cast<uint32_t>(textures.size()) };
VkDescriptorSetVariableDescriptorCountAllocateInfo variableDescCountAI{
	.sType = VK_STRUCTURE_TYPE_DESCRIPTOR_SET_VARIABLE_DESCRIPTOR_COUNT_ALLOCATE_INFO_EXT,
	.descriptorSetCount = 1,
	.pDescriptorCounts = &variableDescCount
};
VkDescriptorSetAllocateInfo texDescSetAlloc{
	.sType = VK_STRUCTURE_TYPE_DESCRIPTOR_SET_ALLOCATE_INFO,
	.pNext = &variableDescCountAI,
	.descriptorPool = descriptorPool,
	.descriptorSetCount = 1,
	.pSetLayouts = &descriptorSetLayoutTex
};
chk(vkAllocateDescriptorSets(device, &texDescSetAlloc, &descriptorSetTex));
```

Without the `VkDescriptorSetVariableDescriptorCountAllocateInfo` in `pNext`, the allocation would use the maximum count from the layout, which is not what we want.

## Writing the descriptors

The set is allocated but empty. We fill the binding with the three image and sampler pairs:

```cpp
VkWriteDescriptorSet writeDescSet{
	.sType = VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET,
	.dstSet = descriptorSetTex,
	.dstBinding = 0,
	.descriptorCount = static_cast<uint32_t>(textureDescriptors.size()),
	.descriptorType = VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER,
	.pImageInfo = textureDescriptors.data()
};
vkUpdateDescriptorSets(device, 1, &writeDescSet, 0, nullptr);
```

The descriptor set is only read by the GPU and never changes after this, so we don't need one copy per frame in flight.

## Build check

Build the project. It should still compile. You won't see the textures yet because the shader and the render loop are still missing, but the texture images are now on the GPU and the descriptor set points at them.

!!! Warning

	If the application exits while loading a texture, check the file names. The loop builds `assets/suzanne0.ktx`, `assets/suzanne1.ktx` and `assets/suzanne2.ktx`. The `.ktx` files are about 5 MB each, so they should load quickly, but on a slow disk the first run may take a moment.
