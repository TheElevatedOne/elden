// For the test rig: how well this frame can be put together from the one before with the motion that is known. The better
// the motion, the smaller the difference.
#include "root.hlsli"

Texture2D<float3> Now : register(t0);
Texture2D<float3> Before : register(t1);
Texture2D<float2> Game : register(t2);
Texture2D<float2> Merged : register(t3);
RWTexture2D<float4> Keep : register(u0);
RWTexture2D<uint> Sums : register(u1);

cbuffer Numbers : register(b0)
{
    uint2 Size;
    float2 Shift;   // how far the camera's offset went since, in pixels
    uint Clear;
    uint4 Part;     // of the picture: from, to
};

float difference(float3 now, float2 at)
{
    float3 before = Before.SampleLevel(Linear, at / Size, 0);
    float a = dot(now, 1), b = dot(before, 1);
    return abs(a - b) / (a + b + 1e-5);
}

[RootSignature(ROOT)]
[numthreads(8, 8, 1)]
void main(uint2 at : SV_DispatchThreadID)
{
    if (Clear)
    {
        Sums[uint2(at.x + at.y * 8, 0)] = 0;
        return;
    }
    if (any(at >= Size))
        return;
    float3 now = Now[at];
    Keep[at] = float4(now, 1);
    float2 scale = Size.y;
    float2 game = at + 0.5 - Game[at] * scale - Shift, merged = at + 0.5 - Merged[at] * scale - Shift;
    // Pixels at the edge have nothing to compare with.
    if (any(merged < 2) || any(merged > float2(Size) - 2) || any(at < Part.xy) || any(at >= Part.zw))
        return;
    uint first = any(abs(Game[at] - Merged[at]) > 1e-7) ? 0 : 8;
    float values[6] = {
        difference(now, game), difference(now, lerp(game, merged, 0.5)), difference(now, merged),
        difference(now, lerp(game, merged, 1.5)), difference(now, lerp(game, merged, 2)), difference(now, lerp(game, merged, -1)) };
    for (uint i = 0; i < 6; i++)
        InterlockedAdd(Sums[uint2(first + i, 0)], uint(values[i] * 1000 + 0.5));
    InterlockedAdd(Sums[uint2(first + 6, 0)], 1);
    InterlockedAdd(Sums[uint2(first + 7, 0)], uint(length((Merged[at] - Game[at]) * scale) * 100 + 0.5));
}
