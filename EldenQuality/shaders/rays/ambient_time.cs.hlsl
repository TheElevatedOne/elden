// Adds this frame's ambient light to that of the previous frames. All of it is half as wide and high as the picture. Where there
// was no ray in this frame the light has a negative fourth part.
// P0: input, history, old ages, output. P1: most frames to keep, new ages. P2: which of 2 x 2 pixels it stands for, now and before.
#include "history.hlsli"

[RootSignature(ROOT)]
[numthreads(8, 8, 1)]
void main(uint2 half_ : SV_DispatchThreadID)
{
    int2 size = int2((Size + 1) / 2);
    if (any(int2(half_) >= size))
        return;
    Texture2D<float4> input = ResourceDescriptorHeap[P0.x];
    Texture2D<float4> history = ResourceDescriptorHeap[P0.y];
    RWTexture2D<float4> output = ResourceDescriptorHeap[P0.w];
    RWTexture2D<float> outAge = ResourceDescriptorHeap[P1.y];
    Texture2D<uint2> guides = ResourceDescriptorHeap[GuideMap];
    uint2 id = min(half_ * 2 + P2.xy, Size - 1);
    float4 now = input[half_];
    Guide g = UnpackGuide(guides[id]);
    if (g.distance > 9e7)
    {
        output[half_] = float4(0, 0, 0, 1);
        outAge[half_] = 0.0;
        return;
    }
    float4 mean = 0.0, square = 0.0;
    float rays = 0.0;
    for (int y = -2; y <= 2; y++)
        for (int x = -2; x <= 2; x++)
        {
            float4 s = input[clamp(int2(half_) + int2(x, y), 0, size - 1)];
            if (s.a < 0.0)
                continue;
            mean += s;
            square += s * s;
            rays += 1.0;
        }
    mean /= max(rays, 1.0);
    float4 spread = sqrt(max(square / max(rays, 1.0) - mean * mean, 0.0));

    Past past = LookBack(half_, P2.xy, P2.zw, g, P0.z);
    bool fresh = now.a >= 0.0;
    float age = 0.0;
    if (past.weight > 0.05)
    {
        float4 old = 0.0;
        for (uint i = 0; i < 4; i++)
            if (past.weights[i] > 0.0)
                old += history[past.corner + int2(i & 1, i >> 1)] * past.weights[i];
        old /= past.weight;
        // Rays of a single frame are too few to judge the old value by, unless it is far off.
        float4 slack = spread * 2.0 + float4(0.02 * White().xxx, 0.02);
        old = clamp(old, mean - slack, mean + slack);
        age = min(past.age + (fresh ? 1.0 : 0.0), P1.x);
        now = fresh ? lerp(old, now, 1.0 / (age + 1.0)) : old;
    }
    else
        now = fresh ? lerp(now, mean, 0.7) : mean;
    output[half_] = now;
    outAge[half_] = age / 255.0;
}
