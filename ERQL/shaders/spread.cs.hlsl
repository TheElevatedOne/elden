// Spreads what else belongs to a scene that was drawn smaller over the whole picture: how things glow, and how they moved.
#include "root.hlsli"

Texture2D<float2> Motion : register(t0);
Texture2D<float3> Glow : register(t1);
RWTexture2D<float2> WholeMotion : register(u0);
RWTexture2D<float3> WholeGlow : register(u1);

cbuffer Numbers : register(b0)
{
    uint2 Whole;
    uint2 Part;
    float2 Offset;  // that the camera was moved by, in pixels of the part
};

[RootSignature(ROOT)]
[numthreads(8, 8, 1)]
void main(uint2 at : SV_DispatchThreadID)
{
    if (any(at >= Whole))
        return;
    float2 from = (at + 0.5) * Part / Whole + Offset;
    WholeMotion[at] = Motion[clamp(int2(floor(from)), 0, int2(Part) - 1)];
    WholeGlow[at] = Glow.SampleLevel(Linear, clamp(from, 0.5, Part - 0.5) / Whole, 0);
}
