// Rays, and what is known about the place they meet.
#include "common.hlsli"

StructuredBuffer<Thing> Things : register(t0);

uint3 Corners(Thing thing, uint index)
{
    ByteAddressBuffer indices = ResourceDescriptorHeap[NonUniformResourceIndex(thing.buffers)];
    if (!(thing.form & SHORT_INDICES))
        return indices.Load3(thing.indices + index * 12);
    uint at = thing.indices + index * 6;
    uint2 pair = indices.Load2(at & ~3u);
    return (at & 2) ? uint3(pair.x >> 16, pair.y & 0xFFFF, pair.y >> 16) : uint3(pair.x & 0xFFFF, pair.x >> 16, pair.y & 0xFFFF);
}

float2 Coordinates(Thing thing, uint3 corners, float2 where)
{
    ByteAddressBuffer vertices = ResourceDescriptorHeap[NonUniformResourceIndex(thing.buffers + (thing.form & SECOND_BUFFER ? 3 : 2))];
    uint offset = thing.form >> 8 & 0xFF, stride = thing.form >> 16;
    uint3 raw = uint3(vertices.Load(corners.x * stride + offset), vertices.Load(corners.y * stride + offset), vertices.Load(corners.z * stride + offset));
    float3 u, v;
    if (thing.form & HALF_COORDINATES)
    {
        u = f16tof32(raw);
        v = f16tof32(raw >> 16);
    }
    else
    {
        u = float3(int3(raw << 16) >> 16) / 2048.0;
        v = float3(int3(raw) >> 16) / 2048.0;
    }
    float3 part = float3(1.0 - where.x - where.y, where);
    return float2(dot(u, part), dot(v, part));
}

float3 Position(Thing thing, uint corner)
{
    ByteAddressBuffer positions = ResourceDescriptorHeap[NonUniformResourceIndex(thing.buffers + 1)];
    if (!(thing.form & HALF_POSITIONS))
        return asfloat(positions.Load3(corner * 12));
    uint2 raw = positions.Load2(corner * 8);
    return float3(f16tof32(raw.x), f16tof32(raw.x >> 16), f16tof32(raw.y));
}

// Leaves, fences and hair are drawn on larger triangles. Farther away than `exact` chance decides, as often as their texture
// is solid: that takes much less time than to look, and nobody can see the difference.
bool IsHole(uint index, uint primitive, float2 where, float level, bool exact)
{
    Thing thing = Things[min(index, Records)];
    if (thing.holes == NOTHING)
        return thing.form & INVISIBLE;
    if (!exact)
        return (Mix(asuint(where.x) ^ Mix(asuint(where.y) + primitive)) & 255) >= thing.tint >> 24;
    float2 uv = Coordinates(thing, Corners(thing, primitive), where) * thing.holesTiling.xy + thing.holesTiling.zw;
    Texture2D<float4> holes = ResourceDescriptorHeap[NonUniformResourceIndex(thing.holes)];
    return holes.SampleLevel(Wrap, uv, level).a < thing.limit;
}

RayDesc Ray(float3 origin, float3 direction, float from, float to)
{
    RayDesc ray;
    ray.Origin = origin;
    ray.Direction = direction;
    ray.TMin = from;
    ray.TMax = to;
    return ray;
}

#define GO_ON(query, level, exact) \
    while (query.Proceed()) \
        if (!IsHole(query.CandidateInstanceContributionToHitGroupIndex() + query.CandidateGeometryIndex(), query.CandidatePrimitiveIndex(), \
            query.CandidateTriangleBarycentrics(), level, query.CandidateTriangleRayT() < exact)) \
            query.CommitNonOpaqueTriangleHit()

struct Hit
{
    bool any;
    float t;
    float3 position;
    float3 direction;
    // What was hit, and where.
    uint record;
    uint primitive;
    float2 where;
    float3x3 object;
};

#define FOUND(query) \
    Hit hit = (Hit)0; \
    hit.t = to; \
    if (query.CommittedStatus() != COMMITTED_TRIANGLE_HIT) \
        return hit; \
    hit.any = true; \
    hit.t = query.CommittedRayT(); \
    hit.position = origin + direction * hit.t; \
    hit.direction = direction; \
    hit.record = min(query.CommittedInstanceContributionToHitGroupIndex() + query.CommittedGeometryIndex(), Records); \
    hit.primitive = query.CommittedPrimitiveIndex(); \
    hit.where = query.CommittedTriangleBarycentrics(); \
    hit.object = (float3x3)query.CommittedObjectToWorld3x4(); \
    return hit

// The nearest thing in a direction. `level`: which size of the textures decides about holes, up to the distance `exact`.
Hit Trace(float3 origin, float3 direction, float from, float to, float level, float exact)
{
    RaytracingAccelerationStructure world = ResourceDescriptorHeap[LevelMap];
    RayQuery<RAY_FLAG_SKIP_PROCEDURAL_PRIMITIVES> query;
    query.TraceRayInline(world, RAY_FLAG_NONE, 0xFF, Ray(origin, direction, from, to));
    GO_ON(query, level, exact);
    FOUND(query);
}

// The same if nothing had holes, which has to be looked at afterwards.
Hit TraceSolid(float3 origin, float3 direction, float from, float to)
{
    RaytracingAccelerationStructure world = ResourceDescriptorHeap[LevelMap];
    RayQuery<RAY_FLAG_SKIP_PROCEDURAL_PRIMITIVES | RAY_FLAG_FORCE_OPAQUE> query;
    query.TraceRayInline(world, RAY_FLAG_NONE, 0xFF, Ray(origin, direction, from, to));
    query.Proceed();
    FOUND(query);
}

// Whether there is anything in a direction. `mask`: which things count, as in the game's own rays.
bool Blocked(float3 origin, float3 direction, float from, float to, float level, float exact, uint mask, uint flags)
{
    RaytracingAccelerationStructure world = ResourceDescriptorHeap[LevelMap];
    RayQuery<RAY_FLAG_SKIP_PROCEDURAL_PRIMITIVES | RAY_FLAG_ACCEPT_FIRST_HIT_AND_END_SEARCH> query;
    query.TraceRayInline(world, flags, mask, Ray(origin, direction, from, to));
    GO_ON(query, level, exact);
    return query.CommittedStatus() == COMMITTED_TRIANGLE_HIT;
}

// The normal of the triangle, on the side that the ray came from.
float3 NormalOf(Hit hit)
{
    Thing thing = Things[hit.record];
    if (thing.form == 0)
        return -hit.direction;
    uint3 corners = Corners(thing, hit.primitive);
    float3 a = Position(thing, corners.x), b = Position(thing, corners.y), c = Position(thing, corners.z);
    float3 n = cross(mul(hit.object, b - a), mul(hit.object, c - a));
    float area = length(n);
    return area > 0.0 ? (dot(n, hit.direction) > 0.0 ? -n / area : n / area) : -hit.direction;
}

// `spread`: how wide the ray is at distance 1.
float3 ColorOf(Hit hit, float spread)
{
    Thing thing = Things[hit.record];
    if (thing.form == 0 || thing.color == NOTHING)
        return 0.3;
    float2 uv = Coordinates(thing, Corners(thing, hit.primitive), hit.where) * thing.colorTiling.xy + thing.colorTiling.zw;
    // As many texels as the ray is wide, if the texture lies on the triangle about once per meter.
    Texture2D<float4> colors = ResourceDescriptorHeap[NonUniformResourceIndex(thing.color)];
    uint width, height, levels;
    colors.GetDimensions(0, width, height, levels);
    float size = log2(max(float(width) * spread * hit.t, 1.0));
    float3 tint = float3(thing.tint & 255, thing.tint >> 8 & 255, thing.tint >> 16 & 255) / 255.0;
    return colors.SampleLevel(Wrap, uv, size).rgb * tint;
}

// Whether the sun reaches a place, from the shadow map of the game. -1 if the map doesn't show that place.
float Sunlit(float3 world, float3 normal)
{
    if (ShadowMap == NOTHING)
        return -1.0;
    ConstantBuffer<Scene> scene = ResourceDescriptorHeap[SceneMap];
    Texture2D<float> shadows = ResourceDescriptorHeap[ShadowMap];
    static const float4 CELLS[3] = {float4(0.0, 0.0, 0.5, 1.0), float4(0.5, 0.0, 0.75, 0.5), float4(0.75, 0.0, 1.0, 0.5)};
    static const float BIAS[3] = {0.03, 0.15, 0.6};
    for (uint i = 0; i < 3; i++)
    {
        float4 w = float4(world + normal * BIAS[i], 1.0);
        float4 p = float4(dot(scene.View[0], w), dot(scene.View[1], w), dot(scene.View[2], w), 1.0);
        float3 at = float3(dot(scene.ToShadow[i * 4], p), dot(scene.ToShadow[i * 4 + 1], p), dot(scene.ToShadow[i * 4 + 2], p));
        float4 cell = CELLS[i] + float4(0.002, 0.004, -0.002, -0.004);
        if (all(at.xy > cell.xy) && all(at.xy < cell.zw))
            return shadows.SampleCmpLevelZero(Compare, at.xy, at.z + 2.0 / 65535.0);
    }
    return -1.0;
}
