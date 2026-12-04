<!--
Copyright (c) 2025-2026, Sascha Willems
SPDX-License-Identifier: CC-BY-SA-4.0
-->

# Step 9: Compiling the shader and building the pipeline

We have a shader source file, but Vulkan can't read Slang. It wants SPIR-V. We'll compile the shader when the application starts, using Slang's library, and then put the resulting module into a graphics pipeline.

Add these globals:

```cpp
VkPipeline pipeline{ VK_NULL_HANDLE };
VkPipelineLayout pipelineLayout{ VK_NULL_HANDLE };
Slang::ComPtr<slang::IGlobalSession> slangGlobalSession;
```

`Slang::ComPtr` is Slang's smart pointer for its COM-like interfaces. It takes care of releasing the objects when they go out of scope.

The compiler setup and pipeline creation in this step go inside `main`, after the descriptor setup from step 7.

## Creating the Slang session

First we create a global session, which is the connection to the Slang compiler:

```cpp
slang::createGlobalSession(slangGlobalSession.writeRef());
```

Then we describe what we want to compile. The target is SPIR-V, using the SPIR-V 1.4 profile. We also ask Slang to emit SPIR-V directly and to use column-major matrices:

```cpp
auto slangTargets{ std::to_array<slang::TargetDesc>({ {.format{SLANG_SPIRV}, .profile{slangGlobalSession->findProfile("spirv_1_4")} } }) };
auto slangOptions{ std::to_array<slang::CompilerOptionEntry>({ { slang::CompilerOptionName::EmitSpirvDirectly, {slang::CompilerOptionValueKind::Int, 1} } }) };
slang::SessionDesc slangSessionDesc{
	.targets{slangTargets.data()},
	.targetCount{SlangInt(slangTargets.size())},
	.defaultMatrixLayoutMode = SLANG_MATRIX_LAYOUT_COLUMN_MAJOR,
	.compilerOptionEntries{slangOptions.data()},
	.compilerOptionEntryCount{uint32_t(slangOptions.size())}
};
```

`spirv_1_4` has been core since Vulkan 1.2, so it's safe with our 1.3 baseline. Column-major is what GLM uses, and it's what the shader expects when it does `mul(matrix, vector)`.

`std::to_array` is a C++20 helper that turns the braced initializer into a `std::array`. Slang's structures want raw pointers and counts, so we pass `.data()` and `.size()`.

Now create the session and load the shader:

```cpp
Slang::ComPtr<slang::ISession> slangSession;
slangGlobalSession->createSession(slangSessionDesc, slangSession.writeRef());
Slang::ComPtr<slang::IModule> slangModule{ slangSession->loadModuleFromSource("triangle", "assets/shader.slang", nullptr, nullptr) };
Slang::ComPtr<ISlangBlob> spirv;
slangModule->getTargetCode(0, spirv.writeRef());
```

The first argument to `loadModuleFromSource` is a module name. It's just an identifier; `"triangle"` is a leftover from the tutorial's original example and doesn't have to match the file name. The second argument is the path to the shader, relative to the working directory.

`getTargetCode(0, ...)` asks for the code for target 0, which is the only target we set up. The blob contains the compiled SPIR-V for both entry points.

!!! Warning

	There's no error checking here. If the shader has a syntax error, `slangModule` may be null and the next line will crash. If you get a crash at startup after this step, compare `assets/shader.slang` with the [original shader](https://github.com/SaschaWillems/HowToVulkan/blob/main/source/assets/shader.slang). Slang's diagnostics aren't printed by this code; adding error handling is a good exercise, but it would make the tutorial longer.

## The shader module

Vulkan wraps SPIR-V in a shader module:

```cpp
VkShaderModuleCreateInfo shaderModuleCI{
	.sType = VK_STRUCTURE_TYPE_SHADER_MODULE_CREATE_INFO,
	.codeSize = spirv->getBufferSize(),
	.pCode = (uint32_t*)spirv->getBufferPointer()
};
VkShaderModule shaderModule{};
chk(vkCreateShaderModule(device, &shaderModuleCI, nullptr, &shaderModule));
```

The blob's data is already a `uint32_t` array in SPIR-V's expected word format; the cast just tells the compiler what the pointer type is. `codeSize` is in bytes.

We keep the module around until cleanup because it's easier to follow the order. It could be destroyed right after pipeline creation, since the pipeline doesn't reference it after that.

## The pipeline layout

The pipeline layout describes the interface between the pipeline and the shader. We have two things to declare: the descriptor set layout for the textures, and a push constant range for the shader data pointer.

```cpp
VkPushConstantRange pushConstantRange{
	.stageFlags = VK_SHADER_STAGE_VERTEX_BIT,
	.size = sizeof(VkDeviceAddress)
};
VkPipelineLayoutCreateInfo pipelineLayoutCI{
	.sType = VK_STRUCTURE_TYPE_PIPELINE_LAYOUT_CREATE_INFO,
	.setLayoutCount = 1,
	.pSetLayouts = &descriptorSetLayoutTex,
	.pushConstantRangeCount = 1,
	.pPushConstantRanges = &pushConstantRange
};
chk(vkCreatePipelineLayout(device, &pipelineLayoutCI, nullptr, &pipelineLayout));
```

The push constant is exactly the size of a device address, because that's what the `uniform ShaderData *shaderData` parameter turned into. It's only used by the vertex shader, so the stage mask is `VK_SHADER_STAGE_VERTEX_BIT`.

The descriptor set layout is the one from step 7. The shader's global `textures` array uses set 0, binding 0, which is what that layout declares.

## Shader stages

Both pipeline stages use the same module, but different entry points. Since both functions are called `main`, the `pName` is the same for both; the `stage` member tells Vulkan which one to use:

```cpp
std::vector<VkPipelineShaderStageCreateInfo> shaderStages{
	{ .sType = VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_CREATE_INFO, .stage = VK_SHADER_STAGE_VERTEX_BIT, .module = shaderModule, .pName = "main" },
	{ .sType = VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_CREATE_INFO, .stage = VK_SHADER_STAGE_FRAGMENT_BIT, .module = shaderModule, .pName = "main" }
};
```

## Vertex input

The vertex input state describes the layout of our `Vertex` struct in memory. We have one binding point, and the stride is the size of one vertex:

```cpp
VkVertexInputBindingDescription vertexBinding{ .binding = 0, .stride = sizeof(Vertex), .inputRate = VK_VERTEX_INPUT_RATE_VERTEX };
std::vector<VkVertexInputAttributeDescription> vertexAttributes{
	{ .location = 0, .binding = 0, .format = VK_FORMAT_R32G32B32_SFLOAT },
	{ .location = 1, .binding = 0, .format = VK_FORMAT_R32G32B32_SFLOAT, .offset = offsetof(Vertex, normal) },
	{ .location = 2, .binding = 0, .format = VK_FORMAT_R32G32_SFLOAT, .offset = offsetof(Vertex, uv) },
};
VkPipelineVertexInputStateCreateInfo vertexInputState{
	.sType = VK_STRUCTURE_TYPE_PIPELINE_VERTEX_INPUT_STATE_CREATE_INFO,
	.vertexBindingDescriptionCount = 1,
	.pVertexBindingDescriptions = &vertexBinding,
	.vertexAttributeDescriptionCount = static_cast<uint32_t>(vertexAttributes.size()),
	.pVertexAttributeDescriptions = vertexAttributes.data(),
};
```

The locations match the order of the fields in `VSInput`: position at 0, normal at 1, UV at 2. The formats are three 32-bit floats for position and normal, two for UV. `offsetof` gives the byte offset of each field inside `Vertex`, so the driver can find the data inside each interleaved vertex.

`VK_VERTEX_INPUT_RATE_VERTEX` means the input advances once per vertex. The other option, `VK_VERTEX_INPUT_RATE_INSTANCE`, advances once per instance and would be used for per-instance data. We're using the instance index in the shader instead.

## Fixed-function state

The input assembly state says we're drawing a list of separate triangles:

```cpp
VkPipelineInputAssemblyStateCreateInfo inputAssemblyState{ .sType = VK_STRUCTURE_TYPE_PIPELINE_INPUT_ASSEMBLY_STATE_CREATE_INFO, .topology = VK_PRIMITIVE_TOPOLOGY_TRIANGLE_LIST };
```

Viewport and scissor are dynamic, so the pipeline doesn't bake in a size. That means we don't have to recreate the pipeline when the window is resized:

```cpp
std::vector<VkDynamicState> dynamicStates{ VK_DYNAMIC_STATE_VIEWPORT, VK_DYNAMIC_STATE_SCISSOR };
VkPipelineDynamicStateCreateInfo dynamicState{ .sType = VK_STRUCTURE_TYPE_PIPELINE_DYNAMIC_STATE_CREATE_INFO, .dynamicStateCount = 2, .pDynamicStates = dynamicStates.data() };
VkPipelineViewportStateCreateInfo viewportState{ .sType = VK_STRUCTURE_TYPE_PIPELINE_VIEWPORT_STATE_CREATE_INFO, .viewportCount = 1, .scissorCount = 1 };
```

We still have to tell the pipeline how many viewports and scissors it will use, even though the values are set at draw time.

Rasterization, multisampling and color blending are left at their defaults:

```cpp
VkPipelineRasterizationStateCreateInfo rasterizationState{ .sType = VK_STRUCTURE_TYPE_PIPELINE_RASTERIZATION_STATE_CREATE_INFO, .lineWidth = 1.0f };
VkPipelineMultisampleStateCreateInfo multisampleState{ .sType = VK_STRUCTURE_TYPE_PIPELINE_MULTISAMPLE_STATE_CREATE_INFO, .rasterizationSamples = VK_SAMPLE_COUNT_1_BIT };
VkPipelineColorBlendAttachmentState blendAttachment{ .colorWriteMask = 0xF };
VkPipelineColorBlendStateCreateInfo colorBlendState{ .sType = VK_STRUCTURE_TYPE_PIPELINE_COLOR_BLEND_STATE_CREATE_INFO, .attachmentCount = 1, .pAttachments = &blendAttachment };
```

`lineWidth = 1.0f` is required even when you're not drawing lines. `colorWriteMask = 0xF` enables writes to all four color channels.

Depth testing is enabled, with writes and a less-or-equal comparison:

```cpp
VkPipelineDepthStencilStateCreateInfo depthStencilState{
	.sType = VK_STRUCTURE_TYPE_PIPELINE_DEPTH_STENCIL_STATE_CREATE_INFO,
	.depthTestEnable = VK_TRUE,
	.depthWriteEnable = VK_TRUE,
	.depthCompareOp = VK_COMPARE_OP_LESS_OR_EQUAL
};
```

`LESS_OR_EQUAL` works with the 0-to-1 depth range we set up through GLM. Fragments closer to the camera have smaller depth values and pass.

## Dynamic rendering

We're not using a `VkRenderPass` object. Instead, the pipeline is told what attachment formats to expect, and the command buffer provides the actual attachments at draw time:

```cpp
VkPipelineRenderingCreateInfo renderingCI{
	.sType = VK_STRUCTURE_TYPE_PIPELINE_RENDERING_CREATE_INFO,
	.colorAttachmentCount = 1,
	.pColorAttachmentFormats = &imageFormat,
	.depthAttachmentFormat = depthFormat
};
```

`imageFormat` and `depthFormat` are the locals we created in step 4. The color format matches the swapchain, and the depth format matches the depth image. If these don't match the actual attachments, validation will complain and rendering will be wrong.

## Creating the pipeline

Finally, wire all the state structures together:

```cpp
VkGraphicsPipelineCreateInfo pipelineCI{
	.sType = VK_STRUCTURE_TYPE_GRAPHICS_PIPELINE_CREATE_INFO,
	.pNext = &renderingCI,
	.stageCount = 2,
	.pStages = shaderStages.data(),
	.pVertexInputState = &vertexInputState,
	.pInputAssemblyState = &inputAssemblyState,
	.pViewportState = &viewportState,
	.pRasterizationState = &rasterizationState,
	.pMultisampleState = &multisampleState,
	.pDepthStencilState = &depthStencilState,
	.pColorBlendState = &colorBlendState,
	.pDynamicState = &dynamicState,
	.layout = pipelineLayout
};
chk(vkCreateGraphicsPipelines(device, VK_NULL_HANDLE, 1, &pipelineCI, nullptr, &pipeline));
```

The `VK_NULL_HANDLE` is the pipeline cache. We're not using one, which means the driver does the full compile every run. For a program this size that's fine; a cache only saves startup time.

`pNext` points at the rendering create info, because dynamic rendering was added after the original pipeline create info was defined.

## Build check

Build and run. The shader is now compiled at startup and the pipeline is created, but there's still no render loop, so the window still flashes and closes.

If pipeline creation fails, the most common causes are:

* The shader failed to compile, so `shaderModule` is invalid.
* The vertex attribute locations don't match `VSInput`.
* The descriptor set layout or push constant range doesn't match what the shader expects.
* The color or depth format doesn't match the attachments.

Turn on the validation layers and read the first error, not the last one. One bad interface usually causes a cascade of follow-up errors.

!!! Tip

	If you want to see the generated SPIR-V, call `slangModule->getTargetCode` and write the blob to a file. RenderDoc can also show you the shader source and the compiled SPIR-V when you capture a frame, which is handy once the render loop is running.
