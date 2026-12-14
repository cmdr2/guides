<!--
Copyright (c) 2025-2026, Sascha Willems
SPDX-License-Identifier: CC-BY-SA-4.0
-->

# Step 5: Loading the mesh

We could draw a hardcoded triangle here, but the goal is a textured model. Loading an `.obj` file is not much harder and gives us something worth looking at. The model is Suzanne, Blender's monkey mascot, and it's in the `assets` folder.

Add the vertex struct and the buffer handles above `main`:

```cpp
struct Vertex {
	glm::vec3 pos;
	glm::vec3 normal;
	glm::vec2 uv;
};
VmaAllocation vBufferAllocation{ VK_NULL_HANDLE };
VkBuffer vBuffer{ VK_NULL_HANDLE };
```

The struct is the CPU-side description of a vertex. Position and normal are three floats each, texture coordinates are two floats. We'll store vertices interleaved, so all of this sits next to each other in memory, one vertex after another.

The loading code goes inside `main`, after the depth buffer from step 4.

## Reading the file

tinyobjloader does the parsing:

```cpp
tinyobj::attrib_t attrib;
std::vector<tinyobj::shape_t> shapes;
std::vector<tinyobj::material_t> materials;
chk(tinyobj::LoadObj(&attrib, &shapes, &materials, nullptr, nullptr, "assets/suzanne.obj"));
```

`attrib` holds flat arrays of positions, normals and texture coordinates. `shapes` holds the faces, with indices into those arrays. `materials` contains the `.mtl` materials, which we ignore because we do our own lighting.

`LoadObj` returns a `bool`, so the `bool` overload of `chk` handles it. The path is relative to the working directory, which is why we checked for the `assets` folder at the start.

!!! Warning

	The `.obj` format stores separate indices for positions, normals and texture coordinates. A single vertex in the file can have, say, position 12, normal 4 and texture coordinate 7. Vulkan's vertex buffers use one index for all attributes. To make them fit, we expand the data: one output vertex per index triplet, and a trivial index buffer that just counts up. That's why indexed rendering doesn't save as much memory here as it would with a modern format like glTF.

## Building the vertex and index arrays

We loop over the faces and pull out the data for each corner:

```cpp
const VkDeviceSize indexCount{ shapes[0].mesh.indices.size() };
std::vector<Vertex> vertices{};
std::vector<uint16_t> indices{};
// Load vertex and index data
for (auto& index : shapes[0].mesh.indices) {
	Vertex v{
		.pos = { attrib.vertices[index.vertex_index * 3], -attrib.vertices[index.vertex_index * 3 + 1], attrib.vertices[index.vertex_index * 3 + 2] },
		.normal = { attrib.normals[index.normal_index * 3], -attrib.normals[index.normal_index * 3 + 1], attrib.normals[index.normal_index * 3 + 2] },
		.uv = { attrib.texcoords[index.texcoord_index * 2], 1.0 - attrib.texcoords[index.texcoord_index * 2 + 1] }
	};
	vertices.push_back(v);
	indices.push_back(indices.size());
}
```

The multiplications by 3 and 2 are because `attrib.vertices`, `attrib.normals` and `attrib.texcoords` are flat arrays of floats, not arrays of structs. Vertex 5's position starts at `5 * 3`.

The minus signs on the y components and the `1.0 -` on the texture v coordinate are there to match Vulkan's coordinate system. Without them the model is upside down and the texture is flipped vertically. If your model looks inside-out but the geometry is otherwise right, this is the first thing to check.

We use `uint16_t` for indices because Suzanne has fewer than 65536 vertices. That keeps the index buffer small. If you swap in a bigger model, you'll need `uint32_t` and `VK_INDEX_TYPE_UINT32`.

We only load `shapes[0]`. Suzanne is a single mesh, so that's all there is. A real loader would walk all shapes and materials.

The last line of the loop gives every new vertex its own index, so `indices` ends up holding 0, 1, 2 and so on. Nothing in the data is shared anymore, and drawing is a simple walk over that list.

## Uploading to the GPU

We put the vertices and indices into one buffer. The vertex data comes first, the index data starts right after it:

```cpp
VkDeviceSize vBufSize{ sizeof(Vertex) * vertices.size() };
VkDeviceSize iBufSize{ sizeof(uint16_t) * indices.size() };
VkBufferCreateInfo bufferCI{
	.sType = VK_STRUCTURE_TYPE_BUFFER_CREATE_INFO,
	.size = vBufSize + iBufSize,
	.usage = VK_BUFFER_USAGE_VERTEX_BUFFER_BIT | VK_BUFFER_USAGE_INDEX_BUFFER_BIT
};
```

The usage flags tell the driver how the buffer will be used. We're not using a separate index buffer, so the same `VkBuffer` gets both flags.

The allocation uses the same pattern as the depth image, with a few different flags:

```cpp
VmaAllocationCreateInfo vBufferAllocCI{
	.flags = VMA_ALLOCATION_CREATE_HOST_ACCESS_SEQUENTIAL_WRITE_BIT | VMA_ALLOCATION_CREATE_HOST_ACCESS_ALLOW_TRANSFER_INSTEAD_BIT | VMA_ALLOCATION_CREATE_MAPPED_BIT,
	.usage = VMA_MEMORY_USAGE_AUTO
};
VmaAllocationInfo vBufferAllocInfo{};
chk(vmaCreateBuffer(allocator, &bufferCI, &vBufferAllocCI, &vBuffer, &vBufferAllocation, &vBufferAllocInfo));
memcpy(vBufferAllocInfo.pMappedData, vertices.data(), vBufSize);
memcpy(((char*)vBufferAllocInfo.pMappedData) + vBufSize, indices.data(), iBufSize);
```

`HOST_ACCESS_SEQUENTIAL_WRITE_BIT` asks for memory the CPU can write to. `HOST_ACCESS_ALLOW_TRANSFER_INSTEAD_BIT` lets VMA fall back to a transfer-only allocation if host-visible VRAM isn't available, but since we also request `MAPPED_BIT`, we get a persistently mapped pointer. `MEMORY_USAGE_AUTO` again lets VMA choose the memory type.

The first `memcpy` writes the vertices at offset 0. The second writes the indices at `vBufSize`, which is exactly where the vertex data ends. The buffer is persistently mapped, so we can write to it at any time. There's no `vkMapMemory` or `vkUnmapMemory` call in the whole program.

!!! Tip

	Storing vertex and index data in host-visible VRAM works well on modern GPUs with resizable BAR. On older systems VMA may put the buffer in system memory instead. That's still correct, just slower. The alternative is a staging buffer and a `vkCmdCopyBuffer`, which is more code for little benefit at this size.

## Check it loaded

Build and run. There won't be anything visible yet, but you can add a temporary line after the loop to make sure the file was parsed:

```cpp
std::cout << vertices.size() << " vertices, " << indices.size() << " indices\n";
```

Suzanne should give you a few thousand of each. If you get zero, the path is wrong or the working directory isn't the project folder.

Remove the print again before the next step, or leave it in if you like the noise.
