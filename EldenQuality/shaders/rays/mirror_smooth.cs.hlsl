// Smooths what rough surfaces mirror, over as many pixels as their roughness spreads it. The last pass says how much of the
// game's own light of the surroundings it replaces.
// P0: input, output, ages. P1: number of the pass, whether it is the last.
#include "common.hlsli"

static const float3 DISK[6] = {
    float3(-0.4706, -0.7427, 0.35), float3(0.8152, -0.4586, 0.3), float3(-0.1500, 0.3000, 0.9),
    float3(-0.9155, 0.2160, 0.3), float3(0.4000, 0.8000, 0.3), float3(0.2700, -0.2900, 0.85)};

[RootSignature(ROOT)]
[numthreads(8, 8, 1)]
void main(uint2 id : SV_DispatchThreadID)
{
    if (any(id >= Size))
        return;
    Texture2D<float4> input = ResourceDescriptorHeap[P0.x];
    RWTexture2D<float4> output = ResourceDescriptorHeap[P0.y];
    Texture2D<float> ages = ResourceDescriptorHeap[P0.z];
    Texture2D<uint2> guides = ResourceDescriptorHeap[GuideMap];
    float4 center = input[id];
    if (center.w < 0.0)
    {
        output[id] = P1.y ? 0.0 : center;
        return;
    }
    Guide g = UnpackGuide(guides[id]);
    float3 position = Along(id + 0.5) * g.distance;
    float part = P1.y ? MirrorPart(id, g, -normalize(position)) : center.w;
    float slope = PixelSize * g.distance;
    // A mirror is sharp, and even a rough surface is where it touches what it shows.
    float cone = g.roughness * g.roughness * 1.2 * min(center.w, 50.0) / max(slope, 1e-5);
    float width = min(cone, 24.0) * lerp(1.0, 0.4, saturate(ages[id] * 255.0 / 12.0));
    if (width < 0.7)
    {
        output[id] = float4(center.xyz, part);
        return;
    }
    if (P1.x == 1)
        width *= 0.5;
    width = max(width, 1.0);
    float sharp = lerp(200.0, 24.0, saturate(g.roughness * 2.0));
    float4 noise = Noise(id, 5 + P1.x);
    float2 turn = float2(cos(noise.x * 2.0 * PI), sin(noise.x * 2.0 * PI));
    float3 sum = center.xyz;
    float weight = 1.0;
    for (uint i = 0; i < 6; i++)
    {
        float2 offset = float2(DISK[i].x * turn.x - DISK[i].y * turn.y, DISK[i].x * turn.y + DISK[i].y * turn.x) * width;
        int2 at = int2(round(float2(id) + offset));
        if (any(at < 0) || any(at >= int2(Size)))
            continue;
        float4 s = input[at];
        if (s.w < 0.0)
            continue;
        Guide n = UnpackGuide(guides[at]);
        float off = abs(dot(Along(at + 0.5) * n.distance - position, g.normal));
        float w = DISK[i].z * exp(-off / (slope * width * 0.5 + 0.003) - abs(n.roughness - g.roughness) * 16.0);
        w *= pow(saturate(dot(n.normal, g.normal)), sharp);
        sum += s.xyz * w;
        weight += w;
    }
    output[id] = float4(sum / weight, part);
}
