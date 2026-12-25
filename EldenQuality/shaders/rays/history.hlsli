// Where the bounced light of a place was in the previous frame. It is kept for one of every 2 x 2 pixels.
#include "common.hlsli"

struct Past
{
    int2 corner;
    float weights[4]; // of the four values from there on; 0 where another surface was
    float weight;     // their sum
    float age;        // how many rays it is made of
};

// `now` and `before`: which of 2 x 2 pixels the values stand for.
Past LookBack(uint2 half_, uint2 now, uint2 before, Guide g, uint agesMap)
{
    Texture2D<float> ages = ResourceDescriptorHeap[agesMap];
    Texture2D<float4> motions = ResourceDescriptorHeap[MotionMap];
    Texture2D<uint2> oldGuides = ResourceDescriptorHeap[OldGuideMap];
    int2 size = int2((Size + 1) / 2);
    uint2 id = min(half_ * 2 + now, Size - 1);
    float4 motion = motions[id];
    float2 at = (((id + 0.5) / Size + motion.xy) * Size - 0.5 - before) * 0.5;
    Past past;
    past.corner = int2(floor(at));
    past.weight = 0.0;
    past.age = 0.0;
    float2 f = at - past.corner;
    float parts[4] = {(1 - f.x) * (1 - f.y), f.x * (1 - f.y), (1 - f.x) * f.y, f.x * f.y};
    for (uint i = 0; i < 4; i++)
    {
        past.weights[i] = 0.0;
        int2 q = past.corner + int2(i & 1, i >> 1);
        if (OldValid == 0.0 || any(q < 0) || any(q >= size))
            continue;
        Guide o = UnpackGuide(oldGuides[min(uint2(q) * 2 + before, Size - 1)]);
        if (abs(o.distance - motion.z) > motion.z * 0.03 + 0.02 || (motion.w == 0.0 && dot(o.normal, g.normal) < 0.5))
            continue;
        past.weights[i] = parts[i];
        past.weight += parts[i];
        past.age += ages[q] * 255.0 * parts[i];
    }
    past.age /= max(past.weight, 1e-6);
    return past;
}
