// The game's picture for FSR, which remembers pictures for a long time. A pixel that is no number, or brighter than any real
// light, would stay in its memory and grow to a rectangle without that colour. The game's own antialiasing has a check for
// this too.
//
// With upscaling the picture fills only a part of the texture. FSR takes its brightness in large blocks that reach past the end
// of that part, so the last row and column go on for a while.
#include "root.hlsli"

Texture2D<float3> Picture : register(t0);
RWTexture2D<float3> Clean : register(u0);

cbuffer Numbers : register(b0)
{
    uint2 Size;
    float Brightest;
};

bool3 number(float3 c)
{
    return (asuint(c) & 0x7FFFFFFF) <= 0x7F800000;
}

[RootSignature(ROOT)]
[numthreads(8, 8, 1)]
void main(uint2 id : SV_DispatchThreadID)
{
    uint2 at = min(id, Size - 1);
    float3 c = Picture[at];
    if (!all(number(c)))
    {
        // The pixels around it know better than nothing at all.
        float3 sum = 0.0;
        float count = 0.0;
        for (int i = 0; i < 4; i++)
        {
            float3 near = Picture[clamp(int2(at) + int2(i & 1 ? 1 : -1, i & 2 ? 1 : -1), 0, int2(Size) - 1)];
            if (all(number(near)))
            {
                sum += min(near, Brightest);
                count += 1.0;
            }
        }
        c = count > 0.0 ? sum / count : 0.0;
    }
    c = clamp(c, 0.0, Brightest);
    Clean[id] = c;
}
