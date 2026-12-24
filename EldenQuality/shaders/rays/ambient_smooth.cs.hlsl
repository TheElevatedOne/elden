// Smooths the ambient light between neighbours that lie on the same surface.
// P0: input, output, ages, distance of the neighbours. P2.xy: which of 2 x 2 pixels it stands for.
#include "common.hlsli"

[RootSignature(ROOT)]
[numthreads(8, 8, 1)]
void main(uint2 half_ : SV_DispatchThreadID)
{
    int2 size = int2((Size + 1) / 2);
    if (any(int2(half_) >= size))
        return;
    Texture2D<float4> input = ResourceDescriptorHeap[P0.x];
    RWTexture2D<float4> output = ResourceDescriptorHeap[P0.y];
    Texture2D<float> ages = ResourceDescriptorHeap[P0.z];
    Texture2D<uint2> guides = ResourceDescriptorHeap[GuideMap];
    uint2 id = min(half_ * 2 + P2.xy, Size - 1);
    Guide g = UnpackGuide(guides[id]);
    float4 center = input[half_];
    if (g.distance > 9e7)
    {
        output[half_] = center;
        return;
    }
    int step_ = (int)P0.w;
    float3 position = Along(id + 0.5) * g.distance;
    float slope = PixelSize * g.distance * 2.0;
    float4 sum = center;
    float weight = 1.0;
    for (int y = -1; y <= 1; y++)
        for (int x = -1; x <= 1; x++)
        {
            // A square that is turned a bit reaches more different pixels over the passes.
            int2 at = int2(half_) + int2(x * step_ + y * (step_ >> 1), y * step_ - x * (step_ >> 1));
            if ((x == 0 && y == 0) || any(at < 0) || any(at >= size))
                continue;
            uint2 full = min(uint2(at) * 2 + P2.xy, Size - 1);
            Guide n = UnpackGuide(guides[full]);
            float off = abs(dot(Along(full + 0.5) * n.distance - position, g.normal));
            float w = x == 0 || y == 0 ? 0.75 : 0.55;
            w *= exp(-off / (slope * step_ * 0.75 + 0.003));
            float same = saturate(dot(n.normal, g.normal));
            same *= same;
            same *= same;
            w *= same * same;
            sum += input[at] * w;
            weight += w;
        }
    output[half_] = sum / weight;
}
