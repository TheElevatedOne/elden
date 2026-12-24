// Adds this frame's ambient light to that of the previous frames. All of it is half as wide and high as the picture.
// P0: input, history, old ages, output. P1: most frames to keep, new ages. P2: which of 2 x 2 pixels it stands for, now and before.
#include "common.hlsli"

[RootSignature(ROOT)]
[numthreads(8, 8, 1)]
void main(uint2 half_ : SV_DispatchThreadID)
{
    int2 size = int2((Size + 1) / 2);
    if (any(int2(half_) >= size))
        return;
    Texture2D<float4> input = ResourceDescriptorHeap[P0.x];
    Texture2D<float4> history = ResourceDescriptorHeap[P0.y];
    Texture2D<float> ages = ResourceDescriptorHeap[P0.z];
    RWTexture2D<float4> output = ResourceDescriptorHeap[P0.w];
    RWTexture2D<float> outAge = ResourceDescriptorHeap[P1.y];
    Texture2D<float4> motions = ResourceDescriptorHeap[MotionMap];
    Texture2D<uint2> guides = ResourceDescriptorHeap[GuideMap];
    Texture2D<uint2> oldGuides = ResourceDescriptorHeap[OldGuideMap];
    uint2 id = min(half_ * 2 + P2.xy, Size - 1);
    float4 now = input[half_];
    Guide g = UnpackGuide(guides[id]);
    if (g.distance > 9e7)
    {
        output[half_] = now;
        outAge[half_] = 0.0;
        return;
    }
    float4 mean = 0.0, square = 0.0;
    for (int y = -2; y <= 2; y++)
        for (int x = -2; x <= 2; x++)
        {
            float4 s = input[clamp(int2(half_) + int2(x, y), 0, size - 1)];
            mean += s;
            square += s * s;
        }
    mean /= 25.0;
    float4 spread = sqrt(max(square / 25.0 - mean * mean, 0.0));

    float4 motion = motions[id];
    float2 at = (((id + 0.5) / Size + motion.xy) * Size - 0.5 - P2.zw) * 0.5;
    int2 corner = int2(floor(at));
    float2 f = at - corner;
    float weights[4] = {(1 - f.x) * (1 - f.y), f.x * (1 - f.y), (1 - f.x) * f.y, f.x * f.y};
    float4 old = 0.0;
    float age = 0.0, weight = 0.0;
    for (uint i = 0; i < 4; i++)
    {
        int2 q = corner + int2(i & 1, i >> 1);
        if (any(q < 0) || any(q >= size))
            continue;
        Guide o = UnpackGuide(oldGuides[min(uint2(q) * 2 + P2.zw, Size - 1)]);
        if (abs(o.distance - motion.z) > motion.z * 0.03 + 0.02 || (motion.w == 0.0 && dot(o.normal, g.normal) < 0.5))
            continue;
        old += history[q] * weights[i];
        age += ages[q] * weights[i];
        weight += weights[i];
    }
    if (weight > 0.05 && OldValid > 0.0)
    {
        old /= weight;
        age = min(age * 255.0 / weight + 1.0, P1.x);
        // Rays of a single frame are too few to judge the old value by, unless it is far off.
        float4 slack = spread * 2.0 + float4(0.02 * White().xxx, 0.02);
        old = clamp(old, mean - slack, mean + slack);
        now = lerp(old, now, 1.0 / (age + 1.0));
    }
    else
    {
        age = 0.0;
        now = lerp(now, mean, 0.7);
    }
    output[half_] = now;
    outAge[half_] = age / 255.0;
}
