// Up to one ray for every 2 x 2 pixels into the half space above them: what it meets sends its own light and hides that of the
// surroundings. Of two neighbours one waits for the next frame, if enough is known about it.
// P0: output, the game's texture for what is close to a surface, ages. P1: how close, a float; the age that is enough. P2: which of
// the 2 x 2 pixels it is this time, and the last time.
#include "shade.hlsli"
#include "history.hlsli"

// In the form of the game's own rays: how open, and the distance as a half float in two bytes.
void Close(uint2 half_, float open, float distance)
{
    if (P0.y == NOTHING)
        return;
    RWTexture2D<float4> close = ResourceDescriptorHeap[P0.y];
    uint h = f32tof16(min(distance, 60000.0));
    close[half_] = float4(open, (h >> 8) / 255.0, (h & 255) / 255.0, 0.0);
}

// Returns how open the place is to what is close.
float Look(uint2 half_, uint2 id, Guide g)
{
    RWTexture2D<float4> output = ResourceDescriptorHeap[P0.x];
    if (g.distance > 9e7)
    {
        output[half_] = float4(0, 0, 0, 1);
        Close(half_, 1.0, g.distance);
        return 1.0;
    }
    float4 noise = Noise(half_, 1);
    float3 x, y;
    Frame3(g.normal, x, y);
    float r = sqrt(noise.x);
    float a = noise.y * 2.0 * PI;
    float3 direction = normalize(x * r * cos(a) + y * r * sin(a) + g.normal * sqrt(max(1.0 - noise.x, 1e-4)));
    float bias = Bias(g.distance);
    float3 world = CameraPlace() + Along(id + 0.5) * g.distance;
    Hit hit = Trace(world + g.normal * bias, direction, bias * 0.5, 100.0, 2.0, 0.0);
    float open = 1.0;
    float3 light = 0.0;
    if (hit.any)
    {
        // What the game has as light of the surroundings here knows of things far away and of the room, but not of what is near.
        // It gives way to near things, and to those that are brighter.
        float3 around = Around(id, g.normal);
        light = LightOf(hit, g.distance + hit.t, Noise(half_, 4).xyz, around);
        RWByteAddressBuffer memory = ResourceDescriptorHeap[MemoryMap];
        float reach = lerp(NearReach, FarReach, smoothstep(0.05, 0.4, asfloat(memory.Load(MemorySize * 16))));
        open = saturate(hit.t / reach);
        open *= open * (3.0 - 2.0 * open);
        open *= saturate(Luminance(around) / max(Luminance(light), 1e-6));
        light *= 1.0 - open;
        light *= min(1.0, 4.0 * White() / max(max(light.x, max(light.y, light.z)), 1e-6));
    }
    output[half_] = Sound(float4(light, open)) ? float4(light, open) : float4(0, 0, 0, 1);
    float close = hit.any && hit.t < asfloat(P1.x) ? 0.0 : 1.0;
    Close(half_, close, g.distance);
    return close;
}

[RootSignature(ROOT)]
[WaveSize(32)]
[numthreads(8, 8, 1)]
void main(uint2 pair : SV_DispatchThreadID)
{
    uint2 size = (Size + 1) / 2;
    // Every fourth frame it is the same one twice, so that each of them gets to all of its 2 x 2 pixels.
    uint first = (pair.y + Count + (Count >> 2)) & 1;
    float close = 1.0;
    [loop]
    for (uint i = 0; i < 2; i++)
    {
        uint2 half_ = uint2(pair.x * 2 + (first ^ i), pair.y);
        if (any(half_ >= size))
            continue;
        uint2 id = min(half_ * 2 + P2.xy, Size - 1);
        Guide g = LoadGuide(id);
        if (i == 1 && g.distance < 9e7)
        {
            Past past = LookBack(half_, P2.xy, P2.zw, g, P0.z);
            if (past.weight > 0.5 && past.age >= P1.y)
            {
                RWTexture2D<float4> output = ResourceDescriptorHeap[P0.x];
                output[half_] = float4(0, 0, 0, -1);
                Close(half_, close, g.distance);
                continue;
            }
        }
        close = Look(half_, id, g);
    }
}
