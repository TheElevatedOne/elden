// Up to one ray for every 2 x 2 pixels into the half space above them: what it meets sends its own light and hides that of the
// surroundings. Of two neighbours one waits for the next frame, if enough is known about it.
// The card works on 32 rays at once, and all of them wait for the slowest. So here all things count as solid. A ray that met a
// leaf where it has a hole goes on in the next pass, together with others of its kind; so do the few of those neighbours that
// need one.
// P0.z: ages. P1.y: the age that is enough. P2.zw: which of the 2 x 2 pixels it was the last time. P3.x: rays for the next pass.
#include "ambient.hlsli"
#include "history.hlsli"

[RootSignature(ROOT)]
[WaveSize(32)]
[numthreads(8, 8, 1)]
void main(uint2 pair : SV_DispatchThreadID)
{
    uint2 size = (Size + 1) / 2;
    // Every fourth frame it is the same one twice, so that each of them gets to all of its 2 x 2 pixels.
    uint first = (pair.y + Count + (Count >> 2)) & 1;
    uint2 one = uint2(pair.x * 2 + first, pair.y), other = uint2(one.x ^ 1, one.y);
    RWTexture2D<float4> output = ResourceDescriptorHeap[P0.x];
    uint2 later[2] = {uint2(0, 0), uint2(0, 0)};
    uint count = 0;
    float close = 1.0;
    if (all(one < size))
    {
        Guide g = LoadGuide(PixelOf(one));
        if (g.distance > 9e7)
        {
            output[one] = float4(0, 0, 0, 1);
            Close(one, 1.0, g.distance);
        }
        else
        {
            Start start = Begin(one, g);
            Hit hit = TraceSolid(start.world, start.direction, start.from, REACH);
            if (hit.any && IsHole(hit.record, hit.primitive, hit.where, LEVEL, false))
                later[count++] = uint2(one.x | one.y << 15, asuint(hit.t * 1.0001 + 0.001));
            else
                close = End(one, g, hit);
        }
    }
    if (all(other < size))
    {
        Guide g = LoadGuide(PixelOf(other));
        if (g.distance > 9e7)
        {
            output[other] = float4(0, 0, 0, 1);
            Close(other, 1.0, g.distance);
        }
        else
        {
            // Plants move, so most of theirs would be new in each frame. But nobody can tell on them.
            bool known = g.plant;
            if (!known)
            {
                Past past = LookBack(other, P2.xy, P2.zw, g, P0.z);
                known = past.weight > 0.5 && past.age >= P1.y;
            }
            if (known)
            {
                output[other] = float4(0, 0, 0, -1);
                // What is close to it, too, the ray of its neighbour tells, now or in the next pass.
                if (count == 0)
                    Close(other, close, g.distance);
                else
                    later[0].x |= 1u << 31;
            }
            else
                later[count++] = uint2(other.x | other.y << 15, 0);
        }
    }
    uint all_ = WaveActiveSum(count);
    if (all_ == 0)
        return;
    RWByteAddressBuffer rest = ResourceDescriptorHeap[P3.x];
    uint at = 0;
    if (WaveIsFirstLane())
    {
        uint was;
        rest.InterlockedAdd(12, all_, at);
        rest.InterlockedMax(0, (at + all_ + 63) / 64, was);
    }
    at = WaveReadLaneFirst(at) + WavePrefixSum(count);
    if (count > 0)
        rest.Store2(16 + at * 8, later[0]);
    if (count > 1)
        rest.Store2(24 + at * 8, later[1]);
}
