// For tests: shows which pixels of a picture are no numbers (red), infinite (blue), negative (green) or very bright (white).
#include "root.hlsli"

Texture2D<float4> Picture : register(t0);

[RootSignature(ROOT)]
float4 main(float4 position : SV_Position) : SV_Target
{
    float3 c = 0.0;
    float near = 0.0;
    for (int y = -3; y <= 3; y++)
        for (int x = -3; x <= 3; x++)
        {
            uint3 v = asuint(Picture[int2(position.xy) + int2(x, y)].rgb);
            uint3 e = v & 0x7F800000, m = v & 0x7FFFFF;
            if (any(and(e == 0x7F800000, m != 0))) c.r = 20.0;
            if (any(and(e == 0x7F800000, m == 0))) c.b = 20.0;
            if (any(v > 0x80000000)) c.g = 20.0;
            if (any(asfloat(v) > 20000.0)) near = 20.0;
        }
    return float4(any(c > 0.0) ? c : near > 0.0 ? near.xxx : Picture[int2(position.xy)].rgb * 0.2, 1.0);
}
