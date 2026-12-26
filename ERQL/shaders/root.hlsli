// What every shader of the mod is given: 32 numbers, up to 16 textures to read and 8 to write.
#define ROOT \
    "RootConstants(num32BitConstants = 32, b0)," \
    "DescriptorTable(SRV(t0, numDescriptors = 16, flags = DESCRIPTORS_VOLATILE | DATA_VOLATILE)," \
    "                UAV(u0, numDescriptors = 8, flags = DESCRIPTORS_VOLATILE | DATA_VOLATILE))," \
    "StaticSampler(s0, filter = FILTER_MIN_MAG_MIP_LINEAR, addressU = TEXTURE_ADDRESS_CLAMP, addressV = TEXTURE_ADDRESS_CLAMP)," \
    "StaticSampler(s1, filter = FILTER_MIN_MAG_MIP_POINT, addressU = TEXTURE_ADDRESS_CLAMP, addressV = TEXTURE_ADDRESS_CLAMP)"

SamplerState Linear : register(s0);
SamplerState Point : register(s1);
