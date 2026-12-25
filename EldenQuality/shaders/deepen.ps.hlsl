// Spreads the depth of a scene that was drawn smaller over the whole picture, for what is still to be drawn into that.
#include "root.hlsli"

Texture2D<float> Depth : register(t0);

cbuffer Numbers : register(b0)
{
    uint2 Whole;
    uint2 Part;
    float2 Offset;  // that the camera was moved by, in pixels of the part
};

[RootSignature(ROOT)]
float main(float4 position : SV_Position) : SV_Depth
{
    int2 at = int2(floor(position.xy * Part / Whole + Offset));
    return Depth[clamp(at, 0, int2(Part) - 1)];
}
