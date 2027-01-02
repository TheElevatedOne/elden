// Only for tests: shows what the rays see. P0: which, output, light.
#include "shade.hlsli"

[RootSignature(ROOT)]
[numthreads(8, 8, 1)]
void main(uint2 id : SV_DispatchThreadID)
{
    if (any(id >= Size))
        return;
    RWTexture2D<float4> output = OutPictures[P0.y];
    if (P0.x == 200)
    {
        // A texture that is ready for writing, as it is.
        RWTexture2D<float4> from = OutPictures[P0.z];
        output[id] = from[id];
        return;
    }
    Texture2D<float4> ambient = Pictures[P0.z];
    Guide g = LoadGuide(id);
    float3 along = Along(id + 0.5);
    float3 direction = normalize(along);
    float unit = White();
    float3 color = 0.0;
    if (P0.x < 10)
    {
        Hit hit = Trace(CameraPlace(), direction, 0.05, 3000.0, 0.0, 1000.0);
        float seen = length(along) * g.distance;
        float3 light;
        if (!hit.any)
            color = float3(0.2, 0.0, 0.2) * unit;
        else if (P0.x == 1)
            color = ColorOf(hit, PixelSize) * unit;
        else if (P0.x == 2)
            color = (NormalOf(hit) * 0.5 + 0.5) * unit;
        else if (P0.x == 3)
            // Red: the ray stops earlier than what the game drew. Blue: later.
            color = float3(saturate((seen - hit.t) * 5.0), saturate(1.0 - abs(seen - hit.t) * 20.0), saturate((hit.t - seen) * 5.0)) * unit;
        else if (P0.x == 4)
            color = Lighted(hit.position, NormalOf(hit), ColorOf(hit, PixelSize), hit.t, Around(id, g.normal));
        else if (P0.x == 5)
            color = FromPicture(hit.position, light) ? light : float3(1, 0, 1) * unit;
        else if (P0.x == 6)
            color = Recall(hit.position, NormalOf(hit), CellLevel(hit.t), light) ? light : float3(1, 0, 1) * unit;
        else if (P0.x == 7)
        {
            float lit = Sunlit(hit.position, NormalOf(hit));
            color = (lit < 0.0 ? float3(1, 0, 1) : lit) * unit;
        }
        else if (P0.x == 8)
            color = Surroundings(NormalOf(hit));
        else if (P0.x == 9)
        {
            // The cascades, where a place is in them, and how deep the map says and the place is.
            ConstantBuffer<Scene> scene = Scenes[SceneMap];
            Texture2D<float> shadows = Values[ShadowMap];
            float4 w = float4(hit.position, 1.0);
            float4 p = float4(dot(scene.View[0], w), dot(scene.View[1], w), dot(scene.View[2], w), 1.0);
            uint i = 0;
            float3 at = float3(dot(scene.ToShadow[i * 4], p), dot(scene.ToShadow[i * 4 + 1], p), dot(scene.ToShadow[i * 4 + 2], p));
            color = all(at.xy == saturate(at.xy)) ? float3(at.xy, 0.0) * 0.3 * unit : 0.0;
            if (id.y < Size.y / 2 && id.x < Size.x / 2)
                color = shadows.SampleLevel(Clamp, (id + 0.5) / (Size / 2), 0) * 4.0 * unit;
        }
    }
    else if (P0.x == 10)
        color = ambient[id].rgb;
    else if (P0.x == 11)
        color = ambient[id].a * unit;
    else if (P0.x == 12)
        color = (g.normal * 0.5 + 0.5) * unit;
    else if (P0.x == 13)
        color = g.roughness * unit;
    else if (P0.x == 15)
        color = Beyond(CameraPlace(), direction, 0.0);
    else if (P0.x == 16)
    {
        TextureCube<float4> mirror = Cubes[MirrorMap];
        color = mirror.SampleLevel(Clamp, direction, 0).rgb;
    }
    else if (P0.x == 17 && P0.w != NOTHING)
    {
        Texture2D<float4> mirror = Pictures[P0.w];
        color = mirror[id].a > 0.0 ? mirror[id].rgb : float3(0.2, 0.0, 0.2) * unit;
    }
    else if (P0.x == 18 || P0.x == 19)
    {
        // What else the game writes down about surfaces.
        Texture2D<float4> materials = Pictures[MaterialMap];
        Texture2D<float4> normals = Pictures[NormalMap];
        Texture2D<float4> colors = Pictures[ColorMap];
        color = (P0.x == 18 ? materials[id].xzw : float3(normals[id].a, colors[id].a, 0.0)) * unit;
    }
    else if (P0.x == 14)
    {
        // The game's light of the surroundings; below whether this is a room.
        RWByteAddressBuffer memory = OutBytes[MemoryMap];
        color = id.y > Size.y - 20 ? (id.x < asfloat(memory.Load(MemorySize * 16)) * Size.x) * unit : Around(id, g.normal);
    }
    output[id] = float4(color, 1.0);
}
