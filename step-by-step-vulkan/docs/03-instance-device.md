<!--
Copyright (c) 2025-2026, Sascha Willems
SPDX-License-Identifier: CC-BY-SA-4.0
-->

# Step 3: Instance and device

This step connects us to Vulkan, picks a GPU and creates the logical device we'll submit work to. We also set up the memory allocator. It's the least visual step of the whole guide, but nothing else works without it.

Add these globals below `updateSwapchain`:

```cpp
VkInstance instance{ VK_NULL_HANDLE };
VkDevice device{ VK_NULL_HANDLE };
VkQueue queue{ VK_NULL_HANDLE };
VmaAllocator allocator{ VK_NULL_HANDLE };
```

Initializing handles to `VK_NULL_HANDLE` is a habit worth keeping. It makes it obvious when something hasn't been created yet, and it prevents accidentally destroying an uninitialized handle later.

The rest of the code in this step goes inside `main`, directly after `volkInitialize()`.

## The instance

The instance is the connection between the application and the Vulkan loader. We start by describing the application:

```cpp
VkApplicationInfo appInfo{
	.sType = VK_STRUCTURE_TYPE_APPLICATION_INFO,
	.pApplicationName = "How to Vulkan",
	.apiVersion = VK_API_VERSION_1_3
};
```

The only important member here is `apiVersion`. Asking for Vulkan 1.3 means the driver knows we want the 1.3 core features without having to enable each one through an extension. `pApplicationName` is just a label; it may show up in driver tools and crash reports.

The instance also needs to know which platform-specific extensions to enable. We could query those ourselves, but SDL already knows what the current platform needs:

```cpp
uint32_t instanceExtensionsCount{ 0 };
char const* const* instanceExtensions{ SDL_Vulkan_GetInstanceExtensions(&instanceExtensionsCount) };
```

This is the main reason we're using SDL instead of writing the platform code by hand. On Windows you'd need `VK_KHR_win32_surface`, on Linux `VK_KHR_wayland_surface` or `VK_KHR_xlib_surface`, and so on. SDL picks the right one for the platform it was compiled for.

Now create the instance:

```cpp
VkInstanceCreateInfo instanceCI{
	.sType = VK_STRUCTURE_TYPE_INSTANCE_CREATE_INFO,
	.pApplicationInfo = &appInfo,
	.enabledExtensionCount = instanceExtensionsCount,
	.ppEnabledExtensionNames = instanceExtensions,
};
chk(vkCreateInstance(&instanceCI, nullptr, &instance));
volkLoadInstance(instance);
```

The call to `volkLoadInstance` is easy to forget. It tells Volk to load the instance-level functions, which we need before we can enumerate devices or create a surface.

!!! Tip

	We're not enabling the validation layers in code here. The easiest way to use them is through the Vulkan Configurator, which forces them on for every application. That keeps the code shorter and works the same way.

## Picking a physical device

The instance can see one or more Vulkan devices. We ask for the list, then let the user pick one with a command line argument:

```cpp
uint32_t deviceCount{ 0 };
chk(vkEnumeratePhysicalDevices(instance, &deviceCount, nullptr));
std::vector<VkPhysicalDevice> devices(deviceCount);
chk(vkEnumeratePhysicalDevices(instance, &deviceCount, devices.data()));
uint32_t deviceIndex{ 0 };
if (argc > 1) {
	deviceIndex = std::stoi(argv[1]);
	assert(deviceIndex < deviceCount);
}
```

Calling an enumerate function twice is a running theme in Vulkan. The first call returns the count, the second fills the array you sized from that count.

Most machines have a single device, so the default index of 0 is almost always right. The command line argument is just there for systems with an integrated and a discrete GPU.

We also print the device name so we know what we ended up on:

```cpp
VkPhysicalDeviceProperties2 deviceProperties{ .sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_PROPERTIES_2 };
vkGetPhysicalDeviceProperties2(devices[deviceIndex], &deviceProperties);
std::cout << "Selected device: " << deviceProperties.properties.deviceName << "\n";
```

!!! Info

	The `2` suffix, as in `VkPhysicalDeviceProperties2` and `vkGetPhysicalDeviceProperties2`, means the structure or function was extended at some point. Vulkan can't change the original definitions without breaking existing applications, so new members are added through these `2` variants and their `pNext` chain.

## Finding a graphics queue

Work isn't submitted to a device directly. It goes to a queue, and queues come in families with different capabilities. We need a family that supports graphics:

```cpp
uint32_t queueFamilyCount{ 0 };
vkGetPhysicalDeviceQueueFamilyProperties(devices[deviceIndex], &queueFamilyCount, nullptr);
std::vector<VkQueueFamilyProperties> queueFamilies(queueFamilyCount);
vkGetPhysicalDeviceQueueFamilyProperties(devices[deviceIndex], &queueFamilyCount, queueFamilies.data());
uint32_t queueFamily{ 0 };
for (size_t i = 0; i < queueFamilies.size(); i++) {
	if (queueFamilies[i].queueFlags & VK_QUEUE_GRAPHICS_BIT) {
		queueFamily = i;
		break;
	}
}
```

Since we also want to present to a window, the queue family has to support presentation for our surface. We can't check that yet because we haven't created the surface. But SDL can tell us whether the physical device and queue family can present:

```cpp
chk(SDL_Vulkan_GetPresentationSupport(instance, devices[deviceIndex], queueFamily));
```

On most GPUs the first queue family supports graphics, compute and present, so the loop usually finds index 0. Still worth checking. There's a longer explanation of queues [here](https://www.howtovulkan.com/#queues).

## Creating the device

The queue family goes into a `VkDeviceQueueCreateInfo`. We only need one queue from it:

```cpp
const float qfpriorities{ 1.0f };
VkDeviceQueueCreateInfo queueCI{
	.sType = VK_STRUCTURE_TYPE_DEVICE_QUEUE_CREATE_INFO,
	.queueFamilyIndex = queueFamily,
	.queueCount = 1,
	.pQueuePriorities = &qfpriorities
};
```

The priority is only relevant when you request multiple queues from the same family. We ask for one, so any value works.

Next come the features. This is where Vulkan 1.3 pays off. Instead of enabling a pile of extensions and feature structures, we enable the core features directly:

```cpp
VkPhysicalDeviceVulkan12Features enabledVk12Features{
	.sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_VULKAN_1_2_FEATURES,
	.descriptorIndexing = true,
	.shaderSampledImageArrayNonUniformIndexing = true,
	.descriptorBindingVariableDescriptorCount = true,
	.runtimeDescriptorArray = true,
	.bufferDeviceAddress = true
};
VkPhysicalDeviceVulkan13Features enabledVk13Features{
	.sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_VULKAN_1_3_FEATURES,
	.pNext = &enabledVk12Features,
	.synchronization2 = true,
	.dynamicRendering = true
};
VkPhysicalDeviceFeatures enabledVk10Features{
	.samplerAnisotropy = VK_TRUE
};
```

The three descriptor indexing flags are what let us put all textures into one array and index it in the shader. `bufferDeviceAddress` is what lets us pass a buffer pointer to the shader instead of a descriptor. `synchronization2` gives us the `vkCmdPipelineBarrier2` and `vkQueueSubmit2` style functions we'll use throughout. `dynamicRendering` removes the need for render pass objects.

The 1.3 features point at the 1.2 features through `pNext`, and the device create info points at the 1.3 features. That's how Vulkan chains feature structures together.

!!! Note

	Enabling a feature here doesn't mean every GPU supports it. We're targeting Vulkan 1.3, which guarantees these particular features. If you want to support older devices, you'd have to query support and provide fallbacks. That's a large part of why older Vulkan code is so verbose.

Only one device extension is needed:

```cpp
const std::vector<const char*> deviceExtensions{ VK_KHR_SWAPCHAIN_EXTENSION_NAME };
```

Despite being called an extension, `VK_KHR_swapchain` is still separate from the 1.3 core and has to be enabled explicitly. Everything else we need is already core.

Create the device:

```cpp
VkDeviceCreateInfo deviceCI{
	.sType = VK_STRUCTURE_TYPE_DEVICE_CREATE_INFO,
	.pNext = &enabledVk13Features,
	.queueCreateInfoCount = 1,
	.pQueueCreateInfos = &queueCI,
	.enabledExtensionCount = static_cast<uint32_t>(deviceExtensions.size()),
	.ppEnabledExtensionNames = deviceExtensions.data(),
	.pEnabledFeatures = &enabledVk10Features
};
chk(vkCreateDevice(devices[deviceIndex], &deviceCI, nullptr, &device));
vkGetDeviceQueue(device, queueFamily, 0, &queue);
```

`vkGetDeviceQueue` gives us the queue handle for index 0 of the family we requested. That `queue` handle is what we'll submit command buffers to later.

## Setting up VMA

Vulkan memory allocation is explicit and verbose. We're using the Vulkan Memory Allocator to avoid most of it. VMA needs a few function pointers and our instance and device:

```cpp
VmaVulkanFunctions vkFunctions{
	.vkGetInstanceProcAddr = vkGetInstanceProcAddr,
	.vkGetDeviceProcAddr = vkGetDeviceProcAddr,
	.vkCreateImage = vkCreateImage
};
VmaAllocatorCreateInfo allocatorCI{
	.flags = VMA_ALLOCATOR_CREATE_BUFFER_DEVICE_ADDRESS_BIT,
	.physicalDevice = devices[deviceIndex],
	.device = device,
	.pVulkanFunctions = &vkFunctions,
	.instance = instance
};
chk(vmaCreateAllocator(&allocatorCI, &allocator));
```

The function pointers are needed because VMA has to resolve some Vulkan functions itself. Providing them explicitly avoids relying on VMA's internal loader, which is useful when you load Vulkan through Volk.

The `VMA_ALLOCATOR_CREATE_BUFFER_DEVICE_ADDRESS_BIT` flag is required for the buffer device address feature. We'll use it in step 6 when we create the shader data buffers.

!!! Tip

	VMA returns `VkResult` too, so the same `chk` helper works for both VMA and Vulkan calls. That's why we didn't need a separate error helper.

## Build and run

```bash
cmake --build build --config Debug
```

Run the executable from the project folder. You should see something like:

```
Selected device: NVIDIA GeForce RTX 4070
```

and then the program exits. No window yet, no rendering, but the instance, device and allocator all exist.

If you have more than one GPU, try passing the index as an argument:

```bash
./build/bin/Debug/HowToVulkan.exe 1
```

The exact path to the executable depends on your generator. With Visual Studio it's usually `build/bin/Debug/HowToVulkan.exe`.

!!! Warning

	If `vkCreateDevice` fails with `VK_ERROR_FEATURE_NOT_PRESENT`, the GPU or driver doesn't support one of the features we enabled. Check that the driver is up to date and that the device really supports Vulkan 1.3. You can look up your device on [vulkan.gpuinfo.org](https://vulkan.gpuinfo.org/listdevices.php?apiversion=1.3).
