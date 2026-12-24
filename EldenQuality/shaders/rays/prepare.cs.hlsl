// Distances, normals and motion in the form that the other passes use.
// P0: guide, motion.
#include "common.hlsli"

[RootSignature(ROOT)]
[numthreads(8, 8, 1)]
void main(uint2 id : SV_DispatchThreadID)
{
    if (any(id >= Size))
        return;
    Texture2D<float> depths = ResourceDescriptorHeap[DepthMap];
    Texture2D<float4> normals = ResourceDescriptorHeap[NormalMap];
    Texture2D<float4> materials = ResourceDescriptorHeap[MaterialMap];
    RWTexture2D<uint2> outGuide = ResourceDescriptorHeap[P0.x];
    RWTexture2D<float4> outMotion = ResourceDescriptorHeap[P0.y];
    float distance = Distance(depths[id]);
    float3 normal = normals[id].xyz * 2.0 - 1.0;
    normal = dot(normal, normal) > 0.01 ? normalize(normal) : float3(0, 1, 0);
    outGuide[id] = PackGuide(distance, normal, 1.0 - materials[id].y, materials[id].z > 0.02);
    float2 uv = (id + 0.5) / Size;
    float3 old = OldScreen(CameraPlace() + Along(id + 0.5) * min(distance, 1e5));
    float2 motion = ToUv(old.xy) - uv;
    float moving = 0.0;
    if (MovedMap != NOTHING)
    {
        // Parts of the picture (two wide and high), distance, whether there is anything.
        Texture2D<float4> moved = ResourceDescriptorHeap[MovedMap];
        float4 m = moved[id];
        if (m.a > 0.5 && abs(m.z - distance) < 0.005 * distance)
        {
            motion = m.xy * float2(-0.5, 0.5);
            moving = 1.0;
        }
    }
    outMotion[id] = float4(motion, old.z, moving);
}
