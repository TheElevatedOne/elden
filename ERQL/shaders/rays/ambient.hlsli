// What both passes with rays for the bounced light have in common.
// P0: output, the game's texture for what is close to a surface. P1.x: how close, a float. P2.xy: which of 2 x 2 pixels it is.
#include "shade.hlsli"

static const float REACH = 100.0;
static const float LEVEL = 2.0;

uint2 PixelOf(uint2 half_)
{
    return min(half_ * 2 + P2.xy, Size - 1);
}

// In the form of the game's own rays: how open, and the distance as a half float in two bytes.
void Close(uint2 half_, float open, float distance)
{
    if (P0.y == NOTHING)
        return;
    RWTexture2D<float4> close = OutPictures[P0.y];
    uint h = f32tof16(min(distance, 60000.0));
    close[half_] = float4(open, (h >> 8) / 255.0, (h & 255) / 255.0, 0.0);
}

struct Start
{
    float3 world;
    float3 direction;
    float from;
};

Start Begin(uint2 half_, Guide g)
{
    float4 noise = Noise(half_, 1);
    float3 x, y;
    Frame3(g.normal, x, y);
    float r = sqrt(noise.x);
    float a = noise.y * 2.0 * PI;
    float bias = Bias(g.distance);
    Start start;
    start.direction = normalize(x * r * cos(a) + y * r * sin(a) + g.normal * sqrt(max(1.0 - noise.x, 1e-4)));
    start.world = CameraPlace() + Along(PixelOf(half_) + 0.5) * g.distance + g.normal * bias;
    start.from = bias * 0.5;
    return start;
}

// The light that a ray brings back. Returns how open the place is to what is close.
float End(uint2 half_, Guide g, Hit hit)
{
    RWTexture2D<float4> output = OutPictures[P0.x];
    float open = 1.0;
    float3 light = 0.0;
    if (hit.any)
    {
        // What the game has as light of the surroundings here knows of things far away and of the room, but not of what is near.
        // It gives way to near things, and to those that are brighter.
        float3 around = Around(PixelOf(half_), g.normal);
        light = LightOf(hit, g.distance + hit.t, Noise(half_, 4).xyz, around);
        RWByteAddressBuffer memory = OutBytes[MemoryMap];
        float reach = lerp(NearReach, FarReach, smoothstep(0.05, 0.4, asfloat(memory.Load(MemorySize * 16))));
        open = saturate(hit.t / reach);
        open *= open * (3.0 - 2.0 * open);
        open *= saturate(Luminance(around) / max(Luminance(light), 1e-6));
        light *= 1.0 - open;
        light *= min(1.0, 4.0 * White() / max(max(light.x, max(light.y, light.z)), 1e-6));
    }
    float close = hit.any && hit.t < asfloat(P1.x) ? 0.0 : 1.0;
    // 2 more in the fourth part: there is something close to it.
    output[half_] = (Sound(float4(light, open)) ? float4(light, open) : float4(0, 0, 0, 1)) + float4(0, 0, 0, close == 0.0 ? 2.0 : 0.0);
    Close(half_, close, g.distance);
    return close;
}
