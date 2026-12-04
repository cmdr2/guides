import ctypes

import xr

instance = xr.create_instance(xr.InstanceCreateInfo())

properties = xr.get_instance_properties(instance)
print("runtime:", properties.runtime_name.decode(), properties.runtime_version)

buffer = (ctypes.c_char * 64)()

xr.result_to_string(instance, xr.Result.SUCCESS, buffer)
print("result:", buffer.value.decode())

xr.result_to_string(instance, xr.Result.ERROR_RUNTIME_FAILURE, buffer)
print("result:", buffer.value.decode())

xr.structure_type_to_string(instance, xr.StructureType.INSTANCE_CREATE_INFO, buffer)
print("structure type:", buffer.value.decode())

xr.destroy_instance(instance)
print("ok")
