// Puts the antialiased picture into the game's target and sharpens it. Like the game's own sharpening this works on stops
// of brightness, so dark and bright parts gain the same. It changes only the brightness, which keeps edges free of
// colours, and lets no pixel go far past its neighbours, which keeps them free of halos.
#include "root.hlsli"

Texture2D<float3> Picture : register(t0);

cbuffer Numbers : register(b0)
{
    float Strength;  // 0: just copy, 0.5: like the game, 1: twice that
};

static const float Beyond = 0.35;  // how far past its neighbours a pixel may go, in stops

float stops(float3 c)
{
    return log2(dot(max(c, 0), float3(0.2126, 0.7152, 0.0722)) + 1e-4);
}

[RootSignature(ROOT)]
float4 main(float4 position : SV_Position) : SV_Target
{
    int2 at = int2(position.xy);
    float3 color = max(Picture[at], 0);
    if (Strength <= 0)
        return float4(color, 1);

    uint2 size;
    Picture.GetDimensions(size.x, size.y);
    int2 last = int2(size) - 1;
    float here = stops(color);
    float4 around = float4(
        stops(Picture[clamp(at + int2(0, -1), 0, last)]),
        stops(Picture[clamp(at + int2(-1, 0), 0, last)]),
        stops(Picture[clamp(at + int2(1, 0), 0, last)]),
        stops(Picture[clamp(at + int2(0, 1), 0, last)]));
    float low = min(here, min(min(around.x, around.y), min(around.z, around.w)));
    float high = max(here, max(max(around.x, around.y), max(around.z, around.w)));
    float sharp = here + 2 * Strength * clamp(here - dot(around, 0.25), -0.5, 0.5);
    sharp = clamp(sharp, low - Beyond, high + Beyond);
    return float4(color * exp2(sharp - here), 1);
}
