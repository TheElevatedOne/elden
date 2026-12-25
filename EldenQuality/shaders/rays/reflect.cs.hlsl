// One ray for each pixel of a smooth surface, in a direction that it mirrors to the camera.
// P0.x: output: light and length of the ray, -1 if there was none.
#include "shade.hlsli"

// A normal of the rough surface that faces the viewer, spread as GGX says (Heitz 2018).
float3 RoughNormal(float3 view, float alpha, float2 u)
{
    float3 v = normalize(float3(alpha * view.xy, view.z));
    float l = v.x * v.x + v.y * v.y;
    float3 a = l > 0.0 ? float3(-v.y, v.x, 0.0) / sqrt(l) : float3(1, 0, 0);
    float3 b = cross(v, a);
    float r = sqrt(u.x);
    float angle = 2.0 * PI * u.y;
    float s = 0.5 * (1.0 + v.z);
    float p = r * cos(angle);
    float q = lerp(sqrt(1.0 - p * p), r * sin(angle), s);
    float3 n = p * a + q * b + sqrt(max(0.0, 1.0 - p * p - q * q)) * v;
    return normalize(float3(alpha * n.xy, max(1e-6, n.z)));
}

[RootSignature(ROOT)]
[WaveSize(32)]
[numthreads(8, 8, 1)]
void main(uint2 id : SV_DispatchThreadID)
{
    if (any(id >= Size))
        return;
    RWTexture2D<float4> output = ResourceDescriptorHeap[P0.x];
    output[id] = float4(0, 0, 0, -1);
    Guide g = LoadGuide(id);
    if (g.distance > 1e4)
        return;
    float3 position = Along(id + 0.5) * g.distance;
    float3 view = -normalize(position);
    if (MirrorPart(id, g, view) <= 0.0)
        return;
    float3 normal = g.normal;
    // A bumpy normal can face away from the camera.
    float facing = dot(normal, view);
    if (facing < 0.05)
        normal = normalize(normal + view * (0.05 - facing));
    float4 noise = Noise(id, 2);
    float3 x, y;
    Frame3(normal, x, y);
    float alpha = max(g.roughness * g.roughness, 0.0005);
    // The longest tail of the spread only makes noise.
    float2 u = float2(noise.x * 0.85, noise.y);
    float3 local = float3(dot(view, x), dot(view, y), dot(view, normal));
    float3 half_ = g.roughness < 0.04 ? float3(0, 0, 1) : RoughNormal(local, alpha, u);
    float3 h = x * half_.x + y * half_.y + normal * half_.z;
    float3 direction = reflect(-view, h);
    if (dot(direction, normal) < 0.02)
        direction = normalize(direction + normal * (0.02 - dot(direction, normal)));
    float bias = Bias(g.distance);
    float3 world = CameraPlace() + position;
    Hit hit = Trace(world + g.normal * bias, direction, bias * 0.5, 3000.0, g.roughness * 3.0, 200.0);
    float3 light = hit.any ? Mirrored(hit, g.distance + hit.t, Noise(id, 4).xyz, g.roughness, PixelSize + alpha, Around(id, g.normal)) : Beyond(world, direction, g.roughness);
    // A single bright spot must not shine for many frames.
    float limit = lerp(60.0, 8.0, saturate(g.roughness * 3.0)) * White();
    light *= min(1.0, limit / max(max(light.x, max(light.y, light.z)), 1e-6));
    output[id] = float4(Sound(float4(light, 0.0)) ? light : 0.0, hit.any ? hit.t : 3000.0);
}
