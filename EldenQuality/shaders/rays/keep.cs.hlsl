// Keeps the light of the surroundings that the game has for every pixel, before that of the rays goes into it: the next frame
// compares what rays meet with it. Half as wide and high.
// P0: input, output.
#include "common.hlsli"

[RootSignature(ROOT)]
[numthreads(8, 8, 1)]
void main(uint2 half_ : SV_DispatchThreadID)
{
    if (any(half_ >= (Size + 1) / 2))
        return;
    Texture2D<float4> input = ResourceDescriptorHeap[P0.x];
    RWTexture2D<float4> output = ResourceDescriptorHeap[P0.y];
    float4 light = float4(input.SampleLevel(Clamp, (half_ * 2 + 1.0) / Size * Share, 0).rgb, 1.0);
    output[half_] = light;
}
