// Puts together how far each pixel moved: what the changed shaders wrote where that is still the front surface, and
// what the game knows everywhere else.
#include "root.hlsli"

Texture2D<float2> Game : register(t0);    // parts of the picture's height
Texture2D<float4> Own : register(t1);     // parts of the picture (two wide and high), distance, whether there is anything
Texture2D<float> Depth : register(t2);    // 1 at the near plane, 0 at the far one
RWTexture2D<float2> Result : register(u0);

cbuffer Numbers : register(b0)
{
    uint2 Size;
    float Near;
    float Far;
    float Aspect;
};

[RootSignature(ROOT)]
[numthreads(8, 8, 1)]
void main(uint2 at : SV_DispatchThreadID)
{
    if (any(at >= Size))
        return;
    float2 motion = Game[at];
    float4 own = Own[at];
    if (own.a > 0.5)
    {
        float distance = Near * Far / (Depth[at] * (Far - Near) + Near);
        // Something else may have been drawn in front since.
        if (abs(own.z - distance) < 0.005 * distance)
            motion = own.xy * float2(0.5 * Aspect, -0.5);
    }
    Result[at] = motion;
}
