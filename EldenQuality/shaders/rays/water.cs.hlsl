// What water mirrors: one ray for each pixel where the changed shaders of the game's water have left their normal.
// P0: input (normal, 2 + smoothness), depth, output (light, times how much of the game's it replaces, and that).
#include "shade.hlsli"

[RootSignature(ROOT)]
[WaveSize(32)]
[numthreads(8, 8, 1)]
void main(uint2 id : SV_DispatchThreadID)
{
    Texture2D<float4> input = ResourceDescriptorHeap[P0.x];
    Texture2D<float> depths = ResourceDescriptorHeap[P0.y];
    RWTexture2D<float4> output = ResourceDescriptorHeap[P0.z];
    uint2 size = Size / 2;
    if (any(id >= size))
        return;
    float4 water = input[id];
    float distance = Distance(depths[id]);
    if (water.a < 1.5 || distance > 1e5)
    {
        output[id] = water.a < 1.5 ? water : 0.0;
        return;
    }
    float roughness = 3.0 - water.a;
    float3 position = Along((id + 0.5) / size * Size) * distance;
    float3 view = -normalize(position);
    float3 normal = normalize(water.xyz);
    float facing = dot(normal, view);
    if (facing < 0.02)
        normal = normalize(normal + view * (0.02 - facing));
    float3 direction = reflect(-view, normal);
    // A steep wave would send the ray into the water. It would meet the next wave there and go up after all.
    if (water.y > 0.5)
        direction = normalize(float3(direction.x, max(abs(direction.y), 0.01), direction.z));
    float3 world = CameraPlace() + position;
    float bias = Bias(distance) * 2.0 + 0.05;
    Hit hit = Trace(world + water.xyz * bias, direction, bias, 3000.0, 1.0, 100.0);
    float4 light;
    if (InPicture(position, direction, min(hit.t, 30.0), Noise(id, 6).x, light.rgb))
        light.a = 1.0;
    else if (hit.any)
        light = float4(Mirrored(hit, distance + hit.t, 0.5, roughness, PixelSize * 2.0 + roughness * roughness, Surroundings(float3(0, 1, 0))), 1.0);
    else
        light = FarAway(world, direction, true);
    light.rgb = Sound(float4(light.rgb, 0.0)) ? min(light.rgb, 60.0 * White()) : 0.0;
    output[id] = float4(light.rgb * light.a, light.a);
}
