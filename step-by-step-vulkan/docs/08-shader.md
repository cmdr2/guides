<!--
Copyright (c) 2025-2026, Sascha Willems
SPDX-License-Identifier: CC-BY-SA-4.0
-->

# Step 8: Writing the shader

Now for the part that runs on the GPU. The shader lives in `assets/shader.slang` and is written in [Slang](https://shader-slang.org/), a shading language that looks a lot like HLSL but has a few conveniences we'll use. All stages go into one file, so the vertex and fragment stages share their structs instead of duplicating them in separate files or includes.

Open `assets/shader.slang` and replace its contents with the code below. The original is in the [upstream repository](https://github.com/SaschaWillems/HowToVulkan/blob/main/source/assets/shader.slang), so you can always compare with it or start over. We'll compile the new shader in the next step; for now we're only writing it. CMake lists the file in the project, but it doesn't compile it. The Slang library does that when the application starts.

## Why Slang

Vulkan doesn't care which shading language you use. It only consumes SPIR-V, and almost anything can be compiled to SPIR-V. GLSL is the traditional choice, but Slang has a few things that make this shader shorter: multiple entry points in one file, C-style structs, and a pointer syntax that plays nicely with buffer device address. There's a short section on it [here](https://www.howtovulkan.com/#shading-language).

A Slang file has no `main()` in the C++ sense. Instead, functions are marked with attributes like `[shader("vertex")]` and `[shader("fragment")]`. The name of the function is the entry point name. Both of ours will be called `main`, and Slang will emit both stages into the same SPIR-V module.

## The data structures

Start with the input vertex. It has to match the `Vertex` struct and the vertex attributes we'll configure in the pipeline:

```hlsl
struct VSInput {
	float3 Pos;
	float3 Normal;
	float2 UV;
};
```

Slang assigns vertex input locations in declaration order when there's no explicit `[[vk::location]]`: `Pos` gets location 0, `Normal` location 1, `UV` location 2. That's exactly what we'll set up in the pipeline. If you reorder these fields, the model will look scrambled.

Next, the texture array:

```hlsl
Sampler2D textures[];
```

`Sampler2D` is a combined image and sampler, which matches the `VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER` descriptor we created in step 7. The empty brackets make it an unbounded array. With descriptor indexing, the shader can index it with a value that isn't known at compile time.

Then the data we send from the CPU:

```hlsl
struct ShaderData {
	float4x4 projection;
	float4x4 view;
	float4x4 model[3]; // We track 3 objects
	float4 lightPos;
	uint32_t selected;
};
```

This has to match the C++ `ShaderData` struct member for member. `float4x4` maps to `glm::mat4`, `float4` to `glm::vec4`, and `uint32_t` to `uint32_t`. The matrix layout is set to column-major when we create the Slang session in the next step, which is the layout GLM uses.

!!! Warning

	If the layouts don't match, you usually don't get a compile error. You get a model that's rotated wrong, a projection that looks broken, or garbage values for `selected`. When something like that happens, check the struct order and the padding first.

Now the output of the vertex stage, which is also the input of the fragment stage:

```hlsl
struct VSOutput {
	float4 Pos : SV_POSITION;
	float3 Normal;
	float2 UV;
	float3 Factor;
	float3 LightVec;
	float3 ViewVec;
	uint32_t InstanceIndex;
};
```

`SV_POSITION` is a system value. In the vertex stage it's the clip-space position the rasterizer needs. In the fragment stage it would contain the pixel position, but we don't read it there. The other members are passed to the fragment stage. Floating-point members are interpolated across the triangle. `InstanceIndex` is an integer, and integer varyings aren't interpolated: every fragment in the triangle sees the same index. That's what we want, since all three vertices of an instance share the same instance index. `Factor` is a float, but all three vertices of an instance write the same value, so interpolation doesn't change it either.

## The vertex stage

Mark the function as the vertex entry point and give it the vertex input, the shader data pointer and the instance index:

```hlsl
[shader("vertex")]
VSOutput main(VSInput input, uniform ShaderData *shaderData, uint instanceIndex : SV_VulkanInstanceID) {
	VSOutput output;
	float4x4 modelMat = shaderData->model[instanceIndex];
	output.Normal = mul((float3x3)mul(shaderData->view, modelMat), input.Normal);
	output.UV = input.UV;
	output.Pos = mul(shaderData->projection, mul(shaderData->view, mul(modelMat, float4(input.Pos.xyz, 1.0))));
	output.Factor = (shaderData->selected == instanceIndex ? 3.0f : 1.0f);
	output.InstanceIndex = instanceIndex;
	// Calculate view vectors required for lighting
	float4 fragPos = mul(mul(shaderData->view, modelMat), float4(input.Pos.xyz, 1.0));
	output.LightVec = shaderData->lightPos.xyz - fragPos.xyz;
	output.ViewVec = -fragPos.xyz;
	return output;
}
```

The `uniform ShaderData *shaderData` parameter is the interesting part. It's a pointer to uniform data with no descriptor binding, so Slang puts the pointer itself into a push constant. In the pipeline layout, that push constant is a single `VkDeviceAddress` (8 bytes). In the render loop, we push the device address of the current frame's shader data buffer. Accessing `shaderData->view` then reads from that buffer on the GPU.

This is the buffer device address trick. Without it, we'd need a uniform buffer descriptor, a descriptor set, and a descriptor update per frame. It's also why we enabled `bufferDeviceAddress` at device creation and passed the allocator flag in step 3.

`SV_VulkanInstanceID` gives us the index of the instance currently being drawn. We'll draw three instances with one `vkCmdDrawIndexed` call, so this is 0, 1 or 2. It indexes the model matrix array.

The rest is matrix math:

* `modelMat` is the model matrix for this instance.
* `output.Normal` transforms the normal into view space. The `(float3x3)` cast drops the translation part, which shouldn't affect a direction. This shortcuts the inverse-transpose, which is fine because our model matrices only contain rotation and translation, no non-uniform scale.
* `output.Pos` is the usual `projection * view * model * position`, with the position promoted to a `float4` with `w = 1`.
* `output.Factor` is 3 for the selected instance and 1 for the others. The fragment shader multiplies the texture color by it, which makes the selected model brighter.

`mul` is HLSL-style matrix multiplication, not component-wise multiplication. With column-major matrices and a column vector, `mul(M, v)` applies `M` to `v`. That's why the order reads inside-out: model first, then view, then projection.

For the lighting, we calculate `fragPos` in view space, then build two vectors:

* `LightVec` points from the fragment to the light.
* `ViewVec` points from the fragment to the camera. In view space the camera is at the origin, so this is just `-fragPos`.

The fragment shader normalizes both later.

!!! Tip

	We're computing the lighting in view space, and `lightPos` is a fixed point in that space. Since our camera only moves along the z axis and never rotates, the light stays in a sensible place relative to the models. A more general application would transform the light position into view space on the CPU or in the shader.

## The fragment stage

The fragment shader takes the output of the vertex stage:

```hlsl
[shader("fragment")]
float4 main(VSOutput input) {
	// Phong lighting
	float3 N = normalize(input.Normal);
	float3 L = normalize(input.LightVec);
	float3 V = normalize(input.ViewVec);
	float3 R = reflect(-L, N);
	float3 diffuse = max(dot(N, L), 0.0025);
	float3 specular = pow(max(dot(R, V), 0.0), 16.0) * 0.75;
```

This is the [Phong reflection model](https://en.wikipedia.org/wiki/Phong_reflection_model). `N` is the surface normal, `L` points to the light, `V` points to the camera and `R` is the reflection of the light around the normal.

`diffuse` is the usual `N dot L`, clamped to a small positive value. The `0.0025` instead of `0.0` gives surfaces facing away from the light a tiny bit of color instead of pure black, which looks less harsh.

`specular` is the highlight. The exponent of 16 controls how tight it is, and `0.75` scales it down so it doesn't blow out the texture.

Then sample the texture:

```hlsl
	// Sample from texture
	float3 color = textures[NonUniformResourceIndex(input.InstanceIndex)].Sample(input.UV).rgb * input.Factor;
	return float4(diffuse * color.rgb + specular, 1.0);
}
```

Each instance uses a different texture, indexed by its instance index. `NonUniformResourceIndex` tells the compiler and the driver that the index can vary between invocations in the same wave or subgroup. Without it, the GPU may assume all invocations read the same descriptor and only fetch one texture, which produces the wrong colors. The validation layers will warn about this too.

`Sample` takes the UV coordinates and returns a `float4`. We only need the RGB part. Multiplying by `Factor` brightens the selected model. The final color is the diffuse lighting times the texture color, plus the specular highlight. Alpha is set to 1 because the swapchain image is opaque.

## The complete file

Put together, `assets/shader.slang` should look like this:

```hlsl
/* Copyright (c) 2025-2026, Sascha Willems
 *
 * SPDX-License-Identifier: MIT
 *
 */

struct VSInput {
	float3 Pos;
	float3 Normal;
	float2 UV;
};

Sampler2D textures[];

struct ShaderData {
	float4x4 projection;
	float4x4 view;
	float4x4 model[3]; // We track 3 objects
	float4 lightPos;
	uint32_t selected;
};

struct VSOutput {
	float4 Pos : SV_POSITION;
	float3 Normal;
	float2 UV;
	float3 Factor;
	float3 LightVec;
	float3 ViewVec;
	uint32_t InstanceIndex;
};

[shader("vertex")]
VSOutput main(VSInput input, uniform ShaderData *shaderData, uint instanceIndex : SV_VulkanInstanceID) {
	VSOutput output;
	float4x4 modelMat = shaderData->model[instanceIndex];
	output.Normal = mul((float3x3)mul(shaderData->view, modelMat), input.Normal);
	output.UV = input.UV;
	output.Pos = mul(shaderData->projection, mul(shaderData->view, mul(modelMat, float4(input.Pos.xyz, 1.0))));
	output.Factor = (shaderData->selected == instanceIndex ? 3.0f : 1.0f);
	output.InstanceIndex = instanceIndex;
	// Calculate view vectors required for lighting
	float4 fragPos = mul(mul(shaderData->view, modelMat), float4(input.Pos.xyz, 1.0));
	output.LightVec = shaderData->lightPos.xyz - fragPos.xyz;
	output.ViewVec = -fragPos.xyz;
	return output;
}

[shader("fragment")]
float4 main(VSOutput input) {
	// Phong lighting
	float3 N = normalize(input.Normal);
	float3 L = normalize(input.LightVec);
	float3 V = normalize(input.ViewVec);
	float3 R = reflect(-L, N);
	float3 diffuse = max(dot(N, L), 0.0025);
	float3 specular = pow(max(dot(R, V), 0.0), 16.0) * 0.75;
	// Sample from texture
	float3 color = textures[NonUniformResourceIndex(input.InstanceIndex)].Sample(input.UV).rgb * input.Factor;
	return float4(diffuse * color.rgb + specular, 1.0);
}
```

With the default Slang layout, the global `textures` array ends up in descriptor set 0, binding 0. That's the descriptor set layout we created in step 7. The `ShaderData*` parameter becomes the push constant that we'll add to the pipeline layout in the next step. Everything lines up without any explicit binding decorations.

## Before moving on

We can't run the shader yet. It needs to be compiled to SPIR-V and attached to a pipeline, which is the next step. If you want to catch syntax errors before that, the Vulkan SDK ships the `slangc` command line compiler:

```bash
slangc assets/shader.slang -target spirv -profile spirv_1_4 -matrix-layout-column-major -o shader.spv
```

It should finish without errors. It may warn that the profile is being extended with capabilities the shader uses; that's Slang adding what the shader needs, and it's harmless. The application doesn't use `shader.spv`, so you can delete it afterwards. This is only a syntax check.

!!! Note

	The vertex and fragment functions are both named `main`. That's allowed because they have different shader stages. When we create the pipeline, both stages will use `pName = "main"`, and Slang will have emitted the right code for each stage into the same module.
