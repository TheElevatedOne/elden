#pragma once
// Shared by all ray tracing shaders: what they are given, the game's camera and its scene. They run with the game's own
// descriptor heap, so they can read everything that the game made ready for its rays.

// How many threads work together. 32 is faster on the cards that can choose, but only shader model 6.6 can ask for it.
#if __SHADER_TARGET_MINOR >= 6
#define LANES [WaveSize(32)]
#else
#define LANES
#endif

#define ROOT \
    "RootConstants(num32BitConstants=16, b0)," \
    "CBV(b1)," \
    "SRV(t0), UAV(u0)," \
    "DescriptorTable(" \
    "SRV(t0, space=1, numDescriptors=unbounded, offset=0, flags=DESCRIPTORS_VOLATILE | DATA_VOLATILE)," \
    "SRV(t0, space=2, numDescriptors=unbounded, offset=0, flags=DESCRIPTORS_VOLATILE | DATA_VOLATILE)," \
    "SRV(t0, space=3, numDescriptors=unbounded, offset=0, flags=DESCRIPTORS_VOLATILE | DATA_VOLATILE)," \
    "SRV(t0, space=4, numDescriptors=unbounded, offset=0, flags=DESCRIPTORS_VOLATILE | DATA_VOLATILE)," \
    "SRV(t0, space=5, numDescriptors=unbounded, offset=0, flags=DESCRIPTORS_VOLATILE | DATA_VOLATILE)," \
    "SRV(t0, space=6, numDescriptors=unbounded, offset=0, flags=DESCRIPTORS_VOLATILE | DATA_VOLATILE)," \
    "UAV(u0, space=1, numDescriptors=unbounded, offset=0, flags=DESCRIPTORS_VOLATILE | DATA_VOLATILE)," \
    "UAV(u0, space=2, numDescriptors=unbounded, offset=0, flags=DESCRIPTORS_VOLATILE | DATA_VOLATILE)," \
    "UAV(u0, space=3, numDescriptors=unbounded, offset=0, flags=DESCRIPTORS_VOLATILE | DATA_VOLATILE)," \
    "UAV(u0, space=4, numDescriptors=unbounded, offset=0, flags=DESCRIPTORS_VOLATILE | DATA_VOLATILE)," \
    "CBV(b0, space=1, numDescriptors=unbounded, offset=0, flags=DESCRIPTORS_VOLATILE | DATA_VOLATILE)," \
    "CBV(b0, space=2, numDescriptors=unbounded, offset=0, flags=DESCRIPTORS_VOLATILE | DATA_VOLATILE)," \
    "CBV(b0, space=3, numDescriptors=unbounded, offset=0, flags=DESCRIPTORS_VOLATILE | DATA_VOLATILE)," \
    "CBV(b0, space=4, numDescriptors=unbounded, offset=0, flags=DESCRIPTORS_VOLATILE | DATA_VOLATILE)," \
    "CBV(b0, space=5, numDescriptors=unbounded, offset=0, flags=DESCRIPTORS_VOLATILE | DATA_VOLATILE))," \
    "StaticSampler(s0, filter=FILTER_MIN_MAG_MIP_LINEAR, addressU=TEXTURE_ADDRESS_CLAMP, addressV=TEXTURE_ADDRESS_CLAMP, addressW=TEXTURE_ADDRESS_CLAMP)," \
    "StaticSampler(s1, filter=FILTER_MIN_MAG_MIP_LINEAR)," \
    "StaticSampler(s2, filter=FILTER_COMPARISON_MIN_MAG_LINEAR_MIP_POINT, comparisonFunc=COMPARISON_GREATER_EQUAL, addressU=TEXTURE_ADDRESS_CLAMP, addressV=TEXTURE_ADDRESS_CLAMP)"

// Everything in the heap by its number, once for each kind of thing. (Shader model 6.6 can do that without a table, but
// Windows 10 doesn't have it.)
Texture2D<float> Values[] : register(t0, space1);
Texture2D<float4> Pictures[] : register(t0, space2);
Texture2D<uint2> Pairs[] : register(t0, space3);
TextureCube<float4> Cubes[] : register(t0, space4);
ByteAddressBuffer Bytes[] : register(t0, space5);
RaytracingAccelerationStructure Worlds[] : register(t0, space6);
RWTexture2D<float> OutValues[] : register(u0, space1);
RWTexture2D<float4> OutPictures[] : register(u0, space2);
RWTexture2D<uint2> OutPairs[] : register(u0, space3);
RWByteAddressBuffer OutBytes[] : register(u0, space4);

static const uint NOTHING = 0xFFFFFFFF;
static const float PI = 3.14159265;

// Per pass: mostly places in the heap.
cbuffer Pass : register(b0)
{
    uint4 P0;
    uint4 P1;
    uint4 P2;
    uint4 P3;
};

// The same for all passes of a frame. Names with "Map" are places in the heap, NOTHING if there is none.
cbuffer Own : register(b1)
{
    uint SceneMap;      // the game's cbSceneParam
    uint RaysMap;       // the game's g_sceneCB
    uint LevelMap;      // the scene that rays meet
    uint AroundMap;     // the game's light of the surroundings in the previous frame, half as wide and high
    uint MirrorMap;     // cube: the surroundings
    uint NormalMap;
    uint DepthMap;
    uint MaterialMap;   // metal, smoothness
    uint ColorMap;
    uint MovedMap;      // how far things moved by themselves
    uint ShadowMap;     // the sun's
    uint OldPictureMap; // the finished picture of the previous frame
    uint GuideMap;      // distance, normal and roughness in 8 bytes
    uint OldGuideMap;
    uint MotionMap;     // to the previous frame in texture coordinates, expected distance there
    uint NoiseMap;
    uint MemoryMap;     // light of places seen before
    uint MemorySize;    // entries, a power of two
    uint Count;         // of frames
    uint HeapStart;
    uint2 Size;
    uint HeapStep;
    float OldValid;     // 0 after a cut
    float NearReach;    // farther surfaces hide nothing of the game's light of the surroundings: in rooms, in the open
    float FarReach;
    float PixelSize;    // of a pixel at distance 1
    uint Records;
    float2 Share;       // of the game's textures that the scene takes up
};

// The parts of the game's cbSceneParam that are needed. Rows of matrices, to be multiplied with a column.
struct Scene
{
    float4 a[3];
    float4 Camera;
    float4 b;
    float4 View[3];
    float4 ToWorld[4];      // from the screen (x, y, depth)
    float4 c[8];
    float4 FromView[4];
    float4 ToScreen[4];     // from places relative to the camera
    float4 OldCamera;
    float4 ToOldScreen[4];
    float4 d[2];
    float4 SunTo;
    float4 e[7];
    float4 ToShadow[16];    // four cascades, from places as the camera sees them
    float4 Cascades;
    float4 f[12];
    float Exposure;         // what the picture is multiplied with in the end
};

// The game's constants for its own rays.
struct Rays
{
    float4 a[4];
    float3 SunTo;
    float Sharpness;
    float4 Sun;             // light
};

ConstantBuffer<Scene> Scenes[] : register(b0, space1);
ConstantBuffer<Rays> RaysOf[] : register(b0, space2);

// Where to look things up for a kind of surface, see things.cs.hlsl.
struct Thing
{
    uint buffers;       // place of the indices; positions, attributes and more attributes follow
    uint indices;       // where they begin
    uint form;          // the bits below, offset and stride of the texture coordinates
    uint color;         // place of the texture, NOTHING if there is none
    uint holes;         // same
    float limit;        // less than this is a hole
    uint tint;          // three bytes of colour, and how much of the texture is solid
    uint bits;          // from the table of materials
    float4 colorTiling;
    float4 holesTiling;
};
static const uint SHORT_INDICES = 1;
static const uint HALF_POSITIONS = 2;
static const uint SECOND_BUFFER = 4;
static const uint HALF_COORDINATES = 8;
static const uint INVISIBLE = 16;

SamplerState Clamp : register(s0);
SamplerState Wrap : register(s1);
SamplerComparisonState Compare : register(s2);

float2 ToUv(float2 screen)
{
    return float2(screen.x * 0.5 + 0.5, 0.5 - screen.y * 0.5);
}

float2 ToScreenPlace(float2 uv)
{
    return float2(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0);
}

// Distance along the view direction, 1e8 for the sky.
float Distance(float depth)
{
    ConstantBuffer<Scene> scene = Scenes[SceneMap];
    return depth <= 0.0 ? 1e8 : 1.0 / (depth * scene.ToWorld[3].z + scene.ToWorld[3].w);
}

// The place at distance 1 along the view direction that a pixel shows, relative to the camera. The pixel's center is at +0.5.
float3 Along(float2 pixel)
{
    ConstantBuffer<Scene> scene = Scenes[SceneMap];
    float2 s = ToScreenPlace(pixel / Size);
    float3 ahead = float3(scene.ToWorld[0].w, scene.ToWorld[1].w, scene.ToWorld[2].w) - scene.Camera.xyz * scene.ToWorld[3].w;
    return float3(dot(scene.ToWorld[0].xy, s), dot(scene.ToWorld[1].xy, s), dot(scene.ToWorld[2].xy, s)) + ahead;
}

float3 CameraPlace()
{
    ConstantBuffer<Scene> scene = Scenes[SceneMap];
    return scene.Camera.xyz;
}

float3 SunTo()
{
    ConstantBuffer<Scene> scene = Scenes[SceneMap];
    return scene.SunTo.xyz;
}

float3 SunLight()
{
    ConstantBuffer<Rays> rays = RaysOf[RaysMap];
    return rays.Sun.xyz;
}

// Whether all four are numbers. One that is infinite or none at all would spread from frame to frame. The bits tell for sure;
// compilers may leave out comparisons.
bool Sound(float4 v)
{
    return all((asuint(v) & 0x7F800000) != 0x7F800000);
}

// Light that shows as white, about.
float White()
{
    ConstantBuffer<Scene> scene = Scenes[SceneMap];
    return 1.0 / max(scene.Exposure, 1e-4);
}

// Where a place was on the screen in the previous frame, and its distance then.
float3 OldScreen(float3 world)
{
    ConstantBuffer<Scene> scene = Scenes[SceneMap];
    float4 p = float4(world - scene.OldCamera.xyz, 1.0);
    float w = dot(scene.ToOldScreen[3], p);
    return float3(float2(dot(scene.ToOldScreen[0], p), dot(scene.ToOldScreen[1], p)) / w, w);
}

float3 Unfold(float2 o)
{
    o = o * 2.0 - 1.0;
    float3 n = float3(o, 1.0 - abs(o.x) - abs(o.y));
    float t = saturate(-n.z);
    n.xy += float2(n.x >= 0.0 ? -t : t, n.y >= 0.0 ? -t : t);
    return normalize(n);
}

float2 Fold(float3 n)
{
    n /= abs(n.x) + abs(n.y) + abs(n.z);
    float2 o = n.z >= 0.0 ? n.xy : (1.0 - abs(n.yx)) * float2(n.x >= 0.0 ? 1.0 : -1.0, n.y >= 0.0 ? 1.0 : -1.0);
    return o * 0.5 + 0.5;
}

struct Guide
{
    float distance;
    float3 normal;
    float roughness;
    bool plant; // light shines through
};

uint2 PackGuide(float distance, float3 normal, float roughness, bool plant)
{
    uint2 n = uint2(saturate(Fold(normal)) * 2047.0 + 0.5);
    return uint2(asuint(distance), n.x | n.y << 11 | (uint)(saturate(roughness) * 511.0 + 0.5) << 22 | (plant ? 1u << 31 : 0));
}

Guide UnpackGuide(uint2 g)
{
    Guide o;
    o.distance = asfloat(g.x);
    o.normal = Unfold(float2(g.y & 2047, (g.y >> 11) & 2047) / 2047.0);
    o.roughness = float(g.y >> 22 & 511) / 511.0;
    o.plant = g.y >> 31;
    return o;
}

Guide LoadGuide(uint2 id)
{
    Texture2D<uint2> guides = Pairs[GuideMap];
    return UnpackGuide(guides[id]);
}

uint Mix(uint a)
{
    a = (a ^ 61) ^ (a >> 16);
    a *= 9;
    a ^= a >> 4;
    a *= 0x27d4eb2d;
    return a ^ (a >> 15);
}

// Four numbers per pixel, spread evenly over the picture and over time.
float4 Noise(uint2 id, uint salt)
{
    Texture2D<float4> noise = Pictures[NoiseMap];
    uint n = Count + salt * 37;
    uint2 shift = uint2(n * 47u, n * 29u) + salt * uint2(17u, 41u);
    float4 blue = noise[(id + (salt == 0 ? 0u : shift / 64u + salt * uint2(23u, 11u))) & 63];
    return frac(blue + float(Count & 1023) * float4(0.61803399, 0.75487767, 0.56984029, 0.81917251));
}

void Frame3(float3 n, out float3 x, out float3 y)
{
    float s = n.z >= 0.0 ? 1.0 : -1.0;
    float a = -1.0 / (s + n.z);
    float b = n.x * n.y * a;
    x = float3(1.0 + s * n.x * n.x * a, s * b, -s * n.x);
    y = float3(b, s + n.y * n.y * a, -n.y);
}

// How much of what a surface mirrors comes from own rays: none for rough surfaces, and for others where hardly anything of it
// would be seen, unless they are smooth. `view`: towards the camera.
float MirrorPart(uint2 id, Guide g, float3 view)
{
    float part = g.plant ? 0.0 : 1.0 - smoothstep(0.4, 0.6, g.roughness);
    if (part <= 0.0)
        return 0.0;
    Texture2D<float4> materials = Pictures[MaterialMap];
    Texture2D<float4> colors = Pictures[ColorMap];
    float3 color = colors[id].rgb;
    float shine = lerp(0.04, max(color.r, max(color.g, color.b)), materials[id].x);
    shine += (max(1.0 - g.roughness, shine) - shine) * pow(1.0 - saturate(dot(g.normal, view)), 5.0);
    float least = lerp(0.015, 0.05, smoothstep(0.2, 0.4, g.roughness));
    return part * smoothstep(least, least * 1.6, shine * part);
}

// How far a ray has to start from the surface: the game may draw a finer shape than the rays meet, and more so far away.
float Bias(float distance)
{
    return 0.01 + distance * 0.0015;
}
