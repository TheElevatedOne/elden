// Remembers the light of what the picture shows, one pixel of each 4 x 4 in every frame.
#include "shade.hlsli"

[RootSignature(ROOT)]
[numthreads(8, 8, 1)]
void main(uint2 block : SV_DispatchThreadID)
{
    uint n = Mix(block.x + Mix(block.y + Mix(Count)));
    uint2 id = block * 4 + uint2(n & 3, (n >> 2) & 3);
    if (any(id >= Size))
        return;
    Guide g = LoadGuide(id);
    if (g.distance > 500.0)
        return;
    float3 along = Along(id + 0.5) * g.distance;
    float3 world = CameraPlace() + along;
    float3 light;
    if (!FromPicture(world, light))
        return;
    uint level = CellLevel(length(along));
    Remember(world, g.normal, level, light);
    Remember(world, g.normal, level + 1, light);
}
