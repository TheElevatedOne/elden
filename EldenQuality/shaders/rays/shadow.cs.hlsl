// Shadows of the sun, and of what is close to a surface, in the place and the form in which the game's own rays leave them:
// how open, and the distance as a half float in two bytes. The game's own smoothing goes on from there.
// P0: output, kind (0 sun, 1 close by, 2 none), first of the noise. P1: reach, width of the sun, both as floats.
#include "trace.hlsli"

static const float FAR = 111.0; // here the game has gone over to its usual shadows

float4 Result(float open, float distance)
{
    uint h = f32tof16(distance);
    return float4(open, (h >> 8) / 255.0, (h & 255) / 255.0, 0.0);
}

[RootSignature(ROOT)]
[WaveSize(32)]
[numthreads(8, 8, 1)]
void main(uint2 id : SV_DispatchThreadID)
{
    RWTexture2D<float4> output = ResourceDescriptorHeap[P0.x];
    bool sun = P0.y != 1;
    uint2 size = sun ? Size : (Size + 1) / 2;
    if (any(id >= size))
        return;
    uint2 pixel = sun ? id : min(id * 2, Size - 1);
    Guide g = LoadGuide(pixel);
    if (P0.y == 2)
    {
        output[id] = Result(0.0, g.distance);
        return;
    }
    if (g.distance > FAR)
    {
        output[id] = Result(1.0, min(g.distance, 60000.0));
        return;
    }
    if (sun && !g.plant && dot(g.normal, SunTo()) <= 0.0)
    {
        output[id] = Result(0.0, g.distance);
        return;
    }
    float4 noise = Noise(id, P0.z);
    float bias = Bias(g.distance);
    float3 world = CameraPlace() + Along(pixel + 0.5) * g.distance + g.normal * bias;
    float reach = asfloat(P1.x);
    float level = clamp(log2(g.distance * 0.1), 0.0, 3.0);
    float3 x, y;
    if (!sun)
    {
        Frame3(g.normal, x, y);
        float r = sqrt(noise.x), a = noise.y * 2.0 * PI;
        float3 direction = normalize(x * r * cos(a) + y * r * sin(a) + g.normal * sqrt(max(1.0 - noise.x, 1e-4)));
        output[id] = Result(Blocked(world, direction, bias * 0.5, reach, level + 1.0, 1.0, 1, RAY_FLAG_CULL_BACK_FACING_TRIANGLES) ? 0.0 : 1.0, g.distance);
        return;
    }
    Frame3(SunTo(), x, y);
    // The shadow map knows where it is dark. Where it says light it can miss small things close by, because it needs some room
    // itself. Only at the edges the rays decide alone.
    float known = 0.0;
    static const float2 AROUND[4] = {float2(1, 0.3), float2(-0.3, 1), float2(-1, -0.3), float2(0.3, -1)};
    float width = 0.03 + g.distance * 0.004;
    for (uint i = 0; i < 4; i++)
        known += Sunlit(world + (x * AROUND[i].x + y * AROUND[i].y) * width, g.normal);
    if (known == 0.0)
    {
        output[id] = Result(0.0, g.distance);
        return;
    }
    if (known == 4.0)
    {
        // Rays don't know of grass anyway, and on leaves nobody would see it.
        if (g.plant)
        {
            output[id] = Result(1.0, g.distance);
            return;
        }
        reach = min(reach, 1.0 + g.distance * 0.03);
    }
    float r = sqrt(noise.x) * asfloat(P1.y), a = noise.y * 2.0 * PI;
    float3 direction = normalize(SunTo() + x * r * cos(a) + y * r * sin(a));
    output[id] = Result(Blocked(world, direction, bias * 0.5, reach, level, 1000.0, 2, RAY_FLAG_CULL_BACK_FACING_TRIANGLES) ? 0.0 : 1.0, g.distance);
}
