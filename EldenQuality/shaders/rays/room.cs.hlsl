// Finds out whether the camera is in the open or in a room, from the rays that get far away. The game's light of the
// surroundings is made for the room there, so that walls some meters away must not darken it once more.
// Also makes the list of rays empty that the first pass for the bounced light leaves to the second. P0.x: this list.
#include "trace.hlsli"

[RootSignature(ROOT)]
[WaveSize(32)]
[numthreads(1, 1, 1)]
void main()
{
    RWByteAddressBuffer rest = ResourceDescriptorHeap[P0.x];
    rest.Store4(0, uint4(0, 1, 1, 0));
    RWByteAddressBuffer memory = ResourceDescriptorHeap[MemoryMap];
    float before = asfloat(memory.Load(MemorySize * 16));
    bool fresh = OldValid == 0.0 || isnan(before) || before < 0.0 || before > 1.0;
    uint rays = fresh ? 96 : 12;
    float far = 0.0;
    for (uint i = 0; i < rays; i++)
    {
        // Even over all directions but the steep ones downwards.
        float2 u = frac(float2(i + 0.5, 0.0) / rays + float2(Count & 1023, i) * 0.61803399 + float2(0.0, (Count & 1023) * 0.75487767));
        float z = u.x * 1.3 - 0.3, r = sqrt(1.0 - z * z), a = u.y * 2.0 * PI;
        far += Blocked(CameraPlace(), float3(r * cos(a), z, r * sin(a)), 0.05, 90.0, 4.0, 0.0, 0xFF, RAY_FLAG_NONE) ? 0.0 : 1.0;
    }
    far /= rays;
    memory.Store(MemorySize * 16, asuint(fresh ? far : lerp(before, far, 0.03)));
}
