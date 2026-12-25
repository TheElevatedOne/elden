// The light that comes from a place that a ray has met: as the previous picture showed it, as it was when it was last seen,
// or worked out from the sun and the surroundings.
#include "trace.hlsli"

static const uint BUCKET = 4;

// Light of places that the camera has seen, kept in cells of space. An entry has four numbers: key, light (three half floats),
// samples so far, frame of the last one. Cells come in sizes of 40 cm times powers of four, chosen by the distance from the
// camera; each sample goes into two sizes.
float CellSize(uint level)
{
    return 0.4 * float(1u << (2 * level));
}

uint CellLevel(float distance)
{
    return (uint)clamp(log2(max(distance * 1.2, 1.0)) * 0.5, 0.0, 4.0);
}

void CellKey(float3 world, float3 normal, uint level, out uint key, out uint slot)
{
    int3 cell = int3(floor(world / CellSize(level)));
    float3 a = abs(normal);
    uint side = a.x > a.y && a.x > a.z ? (normal.x > 0.0 ? 0 : 1) : a.y > a.z ? (normal.y > 0.0 ? 2 : 3) : (normal.z > 0.0 ? 4 : 5);
    uint h = Mix(asuint(cell.x) + Mix(asuint(cell.y) + Mix(asuint(cell.z) + Mix(side + level * 8))));
    key = max(Mix(h ^ 0x9E3779B9) ^ (h >> 7), 1u);
    slot = (h & (MemorySize / BUCKET - 1)) * BUCKET;
}

void Remember(float3 world, float3 normal, uint level, float3 light)
{
    // Whatever gets in here stays for a long time.
    if (!Sound(float4(light, 0.0)))
        return;
    light = clamp(light, 0.0, 60000.0);
    RWByteAddressBuffer memory = ResourceDescriptorHeap[MemoryMap];
    uint key, slot;
    CellKey(world, normal, level, key, slot);
    uint chosen = NOTHING, oldest = slot, oldestAge = 0;
    for (uint i = 0; i < BUCKET; i++)
    {
        uint4 entry = memory.Load4((slot + i) * 16);
        if (entry.x == key)
        {
            chosen = slot + i;
            break;
        }
        uint age = entry.x == 0 ? NOTHING : (Count - entry.w) & 0xFFFFFF;
        if (age >= oldestAge)
        {
            oldestAge = age;
            oldest = slot + i;
        }
    }
    if (chosen == NOTHING)
    {
        memory.Store4(oldest * 16, uint4(key, f32tof16(light.x) | f32tof16(light.y) << 16, f32tof16(light.z) | 1u << 16, Count & 0xFFFFFF));
        return;
    }
    uint4 entry = memory.Load4(chosen * 16);
    float3 old = float3(f16tof32(entry.y), f16tof32(entry.y >> 16), f16tof32(entry.z));
    uint samples = min((entry.z >> 16) + 1, 48);
    light = lerp(old, light, 1.0 / samples);
    memory.Store4(chosen * 16, uint4(key, f32tof16(light.x) | f32tof16(light.y) << 16, f32tof16(light.z) | samples << 16, Count & 0xFFFFFF));
}

bool Recall(float3 world, float3 normal, uint first, out float3 light)
{
    RWByteAddressBuffer memory = ResourceDescriptorHeap[MemoryMap];
    light = 0.0;
    for (uint level = first; level < first + 2; level++)
    {
        uint key, slot;
        CellKey(world, normal, level, key, slot);
        for (uint i = 0; i < BUCKET; i++)
        {
            uint4 entry = memory.Load4((slot + i) * 16);
            if (entry.x == key)
            {
                light = float3(f16tof32(entry.y), f16tof32(entry.y >> 16), f16tof32(entry.z));
                return true;
            }
        }
    }
    return false;
}

// What the previous picture showed at this place, if it was in it.
bool FromPicture(float3 world, out float3 light)
{
    light = 0.0;
    if (OldPictureMap == NOTHING || OldValid == 0.0)
        return false;
    float3 p = OldScreen(world);
    if (p.z <= 0.05 || any(abs(p.xy) > 0.99))
        return false;
    float2 uv = ToUv(p.xy);
    Texture2D<uint2> oldGuides = ResourceDescriptorHeap[OldGuideMap];
    float seen = asfloat(oldGuides[uint2(uv * Size)].x);
    if (abs(seen - p.z) > p.z * 0.02 + 0.06)
        return false;
    Texture2D<float4> picture = ResourceDescriptorHeap[OldPictureMap];
    light = picture.SampleLevel(Clamp, uv, 0).xyz;
    light = Sound(float4(light, 0.0)) ? clamp(light, 0.0, 200.0 * White()) : 0.0;
    return true;
}

// Looks along a ray in the picture itself: grass and reed are nowhere else. `position`: relative to the camera, `reach`: how
// far, for example to what a ray has met.
bool InPicture(float3 position, float3 direction, float reach, float noise, out float3 light)
{
    light = 0.0;
    ConstantBuffer<Scene> scene = ResourceDescriptorHeap[SceneMap];
    Texture2D<float> depths = ResourceDescriptorHeap[DepthMap];
    float4 p = float4(position, 1.0), q = float4(position + direction * reach, 1.0);
    float3 a = float3(dot(scene.ToScreen[0], p), dot(scene.ToScreen[1], p), dot(scene.ToScreen[3], p));
    float3 b = float3(dot(scene.ToScreen[0], q), dot(scene.ToScreen[1], q), dot(scene.ToScreen[3], q));
    if (a.z < 0.1)
        return false;
    if (b.z < 0.1)
        b = lerp(a, b, (a.z - 0.1) / (a.z - b.z));
    float2 from = ToUv(a.xy / a.z), way = ToUv(b.xy / b.z) - from;
    float2 border = (float2(way.x > 0.0 ? 1.0 : 0.0, way.y > 0.0 ? 1.0 : 0.0) - from) / select(abs(way) < 1e-6, 1e-6, way);
    float all_ = saturate(min(border.x, border.y));
    uint steps = (uint)clamp(length(way * all_ * Size) / 8.0, 4.0, 40.0);
    float before = a.z;
    for (uint i = 0; i < steps; i++)
    {
        float s = all_ * (i + noise) / steps;
        uint2 at = min(uint2((from + way * s) * Size), Size - 1);
        float here = 1.0 / lerp(1.0 / a.z, 1.0 / b.z, s);
        float seen = Distance(depths[at]);
        // Between the last step and this one the ray went through something, not far behind it.
        if (max(here, before) > seen + 0.01 && min(here, before) < seen + 0.08 + seen * 0.01)
            return FromPicture(CameraPlace() + Along(at + 0.5) * seen, light);
        before = here;
    }
    return false;
}

float Luminance(float3 color)
{
    return dot(color, float3(0.2126, 0.7152, 0.0722));
}

float3 Surroundings(float3 normal)
{
    // The game has a second cube for rough surfaces, but leaves it empty. The smallest size of this one is blurred nearly as much.
    TextureCube<float4> mirror = ResourceDescriptorHeap[MirrorMap];
    return mirror.SampleLevel(Clamp, normal, 4).rgb;
}

// The game's light of the surroundings on a pixel, as it was in the previous frame.
float3 Around(uint2 id, float3 normal)
{
    if (AroundMap == NOTHING || OldValid == 0.0)
        return Surroundings(normal);
    Texture2D<float4> motions = ResourceDescriptorHeap[MotionMap];
    Texture2D<float4> around = ResourceDescriptorHeap[AroundMap];
    float3 light = around.SampleLevel(Clamp, (id + 0.5) / Size + motions[id].xy, 0).rgb;
    return Sound(float4(light, 0.0)) ? light : Surroundings(normal);
}

// Light of a surface that is worked out: sun and surroundings.
float3 Lighted(float3 world, float3 normal, float3 color, float distance, float3 around)
{
    float3 light = around * 0.7;
    float towards = dot(normal, SunTo());
    if (towards > 0.0)
    {
        float lit = Sunlit(world, normal);
        if (lit < 0.0)
        {
            float bias = Bias(distance);
            lit = Blocked(world + normal * bias, SunTo(), bias, 200.0, 3.0, 2.0, 2, RAY_FLAG_NONE) ? 0.0 : 1.0;
        }
        light += SunLight() * (towards * lit / PI);
    }
    return light * color;
}

// Things farther away than all that rays can meet, if the previous picture shows them. The sky lights the world more brightly
// than it looks, so it counts only with `sky`. The fourth number says how much of it to take.
float4 FarAway(float3 world, float3 direction, bool sky)
{
    if (OldPictureMap == NOTHING || OldValid == 0.0)
        return 0.0;
    Texture2D<uint2> oldGuides = ResourceDescriptorHeap[OldGuideMap];
    float start = OldScreen(world).z, along = OldScreen(world + direction).z - start;
    if (along < 0.02)
        return 0.0;
    // Closer and closer to where the ray and what is seen there are at the same distance.
    float t = 1500.0;
    float3 p = 0.0;
    float seen = 0.0;
    for (uint i = 0; i < 5; i++)
    {
        p = OldScreen(world + direction * t);
        if (p.z <= 0.0 || any(abs(p.xy) > 0.995))
            return 0.0;
        seen = asfloat(oldGuides[uint2(ToUv(p.xy) * Size)].x);
        if (seen < 100.0)
            return 0.0;
        t = clamp((min(seen, 20000.0) - start) / along, 50.0, 20000.0);
    }
    if (seen > 9e7 ? !sky : abs(p.z - seen) > seen * 0.15)
        return 0.0;
    Texture2D<float4> picture = ResourceDescriptorHeap[OldPictureMap];
    float3 light = picture.SampleLevel(Clamp, ToUv(p.xy), 0).xyz;
    if (!Sound(float4(light, 0.0)))
        return 0.0;
    return float4(clamp(light, 0.0, 200.0 * White()), saturate((1.0 - max(abs(p.x), abs(p.y))) * 8.0));
}

// What is behind everything that rays can meet.
float3 Beyond(float3 world, float3 direction, float roughness)
{
    TextureCube<float4> mirror = ResourceDescriptorHeap[MirrorMap];
    float3 cube = mirror.SampleLevel(Clamp, direction, saturate(roughness * 1.5) * 4.0).rgb;
    float4 far = FarAway(world, direction, false);
    return lerp(cube, far.rgb, far.a);
}

// The light of a place that a mirror shows. Sharp ones need its texture, not what was remembered of its neighbourhood.
float3 Mirrored(Hit hit, float distance, float3 noise, float roughness, float spread, float3 around)
{
    float3 light;
    if (FromPicture(hit.position, light))
        return light;
    float3 normal = NormalOf(hit);
    uint level = CellLevel(distance);
    if (roughness > 0.25 && Recall(hit.position + (noise - 0.5) * 0.8 * CellSize(level), normal, level, light))
        return light;
    return Lighted(hit.position, normal, ColorOf(hit, spread), distance, around);
}

// What nobody knows yet is guessed; study.cs.hlsl finds it out.
float3 LightOf(Hit hit, float distance, float3 noise, float3 around)
{
    float3 light;
    if (FromPicture(hit.position, light))
        return light;
    // A random shift of the place blends neighbouring cells into each other.
    uint level = CellLevel(distance);
    if (Recall(hit.position + (noise - 0.5) * 0.8 * CellSize(level), NormalOf(hit), level, light))
        return light;
    return around * 0.25;
}
