// The light from the rays for every pixel, from those of the 2 x 2 pixels around it that lie on the same surface.
// P0: input, output. P2.xy: which of 2 x 2 pixels the input stands for.
#include "common.hlsli"

[RootSignature(ROOT)]
[numthreads(8, 8, 1)]
void main(uint2 id : SV_DispatchThreadID)
{
    if (any(id >= Size))
        return;
    Texture2D<float4> ambient = ResourceDescriptorHeap[P0.x];
    RWTexture2D<float4> output = ResourceDescriptorHeap[P0.y];
    Guide g = LoadGuide(id);
    if (g.distance > 9e7)
    {
        output[id] = float4(0, 0, 0, 1);
        return;
    }
    float3 position = Along(id + 0.5) * g.distance;
    float slope = PixelSize * g.distance * 2.0;
    float2 at = (float2(id) - P2.xy) * 0.5;
    int2 corner = int2(floor(at));
    float2 f = at - corner;
    float weights[4] = {(1 - f.x) * (1 - f.y), f.x * (1 - f.y), (1 - f.x) * f.y, f.x * f.y};
    float4 sum = 0.0;
    float weight = 0.0;
    for (uint i = 0; i < 4; i++)
    {
        int2 q = clamp(corner + int2(i & 1, i >> 1), 0, int2((Size + 1) / 2) - 1);
        uint2 full = min(uint2(q) * 2 + P2.xy, Size - 1);
        Guide n = LoadGuide(full);
        float off = abs(dot(Along(full + 0.5) * n.distance - position, g.normal));
        float w = (weights[i] + 0.02) * (exp(-off / (slope + 0.003)) + 1e-4);
        float same = saturate(dot(n.normal, g.normal));
        same *= same;
        w *= same * same + 1e-3;
        sum += ambient[q] * w;
        weight += w;
    }
    output[id] = sum / weight;
}
