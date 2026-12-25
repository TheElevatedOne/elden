// The rays that are left after the first pass for the bounced light: which of 2 x 2 pixels, and from which distance on.
// P3.y: these rays.
#include "ambient.hlsli"

[RootSignature(ROOT)]
[WaveSize(32)]
[numthreads(64, 1, 1)]
void main(uint index : SV_DispatchThreadID)
{
    ByteAddressBuffer rest = ResourceDescriptorHeap[P3.y];
    if (index >= rest.Load(12))
        return;
    uint2 ray = rest.Load2(16 + index * 8);
    uint2 half_ = uint2(ray.x & 0x7FFF, ray.x >> 15 & 0x7FFF);
    Guide g = LoadGuide(PixelOf(half_));
    Start start = Begin(half_, g);
    Hit hit = Trace(start.world, start.direction, max(start.from, asfloat(ray.y)), REACH, LEVEL, 0.0);
    float close = End(half_, g, hit);
    if (ray.x >> 31)
    {
        uint2 other = uint2(half_.x ^ 1, half_.y);
        Close(other, close, LoadGuide(PixelOf(other)).distance);
    }
}
