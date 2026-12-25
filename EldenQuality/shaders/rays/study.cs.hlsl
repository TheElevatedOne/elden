// Works out the light of places that the camera doesn't see, for few pixels in each frame, and remembers it. Together with
// the other work on every pixel this would take many times as long.
// P0.x: how many blocks of 8 x 8 pixels there are for each that is done, in both directions.
#include "shade.hlsli"

[RootSignature(ROOT)]
[WaveSize(32)]
[numthreads(8, 8, 1)]
void main(uint2 id : SV_DispatchThreadID, uint2 group : SV_GroupID)
{
    uint n = Mix(group.x + Mix(group.y + Mix(Count)));
    uint2 half_ = (group * P0.x + uint2(n, n >> 8) % P0.x) * 8 + (id & 7);
    if (any(half_ >= (Size + 1) / 2))
        return;
    uint2 pixel = min(half_ * 2, Size - 1);
    Guide g = LoadGuide(pixel);
    if (g.distance > 1e4)
        return;
    float4 noise = Noise(half_, 5);
    float3 x, y;
    Frame3(g.normal, x, y);
    float r = sqrt(noise.x), a = noise.y * 2.0 * PI;
    float3 direction = normalize(x * r * cos(a) + y * r * sin(a) + g.normal * sqrt(max(1.0 - noise.x, 1e-4)));
    float bias = Bias(g.distance);
    float3 world = CameraPlace() + Along(pixel + 0.5) * g.distance + g.normal * bias;
    Hit hit = Trace(world, direction, bias * 0.5, 100.0, 2.0, 1.0);
    float3 light;
    if (!hit.any || FromPicture(hit.position, light))
        return;
    float distance = g.distance + hit.t;
    float3 normal = NormalOf(hit);
    light = Lighted(hit.position, normal, ColorOf(hit, 0.2), distance, Around(pixel, g.normal));
    uint level = CellLevel(distance);
    Remember(hit.position, normal, level, light);
    Remember(hit.position, normal, level + 1, light);
}
