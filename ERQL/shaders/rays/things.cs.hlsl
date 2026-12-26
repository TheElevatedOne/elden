// Once per frame: puts together what a ray needs to know about every kind of surface that it can meet, from the table that
// the game made for its own rays and from what is known about the game's materials.
// P0: number of records, bytes per record.
#include "common.hlsli"

ByteAddressBuffer Table : register(t0);
RWStructuredBuffer<Thing> Things : register(u0);

// The game's l_modelCB.
struct Model
{
    uint shortIndices;
    uint firstIndex;
    uint halfPositions;
    uint shortSizes;
    uint2 strides;
    uint skin;
};

struct Rows
{
    float4 rows[16];
};

struct ManyRows
{
    float4 rows[64];
};

ConstantBuffer<Model> Models[] : register(b0, space3);
ConstantBuffer<Rows> RowsOf[] : register(b0, space4);
ConstantBuffer<ManyRows> ManyRowsOf[] : register(b0, space5);

uint Place(uint address)
{
    return (address - HeapStart) / HeapStep;
}

[RootSignature(ROOT)]
[numthreads(64, 1, 1)]
void main(uint index : SV_DispatchThreadID)
{
    if (index > P0.x)
        return;
    uint at = index * P0.y;
    // Behind the shaders (32 bytes) and three tables is the number that rays/materials.rs has put there.
    uint bits = index < P0.x && P0.y >= 64 ? Table.Load(at + 56) : 0;
    Thing thing = (Thing)0;
    thing.color = NOTHING;
    thing.holes = NOTHING;
    thing.bits = bits;
    // Without a number it is something that the game leaves out or knows nothing about. The former has shaders for that.
    if (bits == 0 && index < P0.x && any(Table.Load4(at) != 0))
        thing.form = INVISIBLE;
    if (bits != 0)
    {
        // Three tables: constants, buffers, textures. Each is an address of 8 bytes.
        uint constants = Place(Table.Load(at + 32));
        uint buffers = Place(Table.Load(at + 40));
        uint textures = Place(Table.Load(at + 48));
        ConstantBuffer<Model> model = Models[NonUniformResourceIndex(constants)];
        ConstantBuffer<Rows> tiling = RowsOf[NonUniformResourceIndex(constants + 1)];
        ConstantBuffer<ManyRows> material = ManyRowsOf[NonUniformResourceIndex(constants + 3)];
        bool second = bits & 1, tree = bits >> 26 & 1;
        thing.buffers = buffers;
        thing.indices = model.firstIndex;
        thing.form = (model.shortIndices ? SHORT_INDICES : 0) | (model.halfPositions ? HALF_POSITIONS : 0) |
            (second ? SECOND_BUFFER : 0) | (tree ? HALF_COORDINATES : 0);
        uint offset = tree ? 8 : (second ? 8 : 24) + (model.skin ? (model.shortSizes ? 12 : 8) : 0) + (bits >> 1 & 1) * 4;
        uint stride = second ? model.strides.y : model.strides.x;
        thing.form |= offset << 8 | stride << 16;
        uint holes = bits >> 2 & 31, color = bits >> 11 & 31, tint = bits >> 20 & 63, row = bits >> 16 & 15;
        // An unknown material: the first texture is the main one nearly always.
        if (bits >> 30 & 1)
            color = holes = row = tint = 0;
        thing.colorTiling = tree ? float4(1, 1, 0, 0) : tiling.rows[row];
        thing.holesTiling = tree ? float4(1, 1, 0, 0) : tiling.rows[bits >> 7 & 15];
        if (color != 31)
            thing.color = textures + color;
        if (holes != 31 && (bits >> 27 & 1))
            thing.holes = textures + holes;
        thing.limit = material.rows[1].x;
        float3 t = tint == 0 ? 1.0 : saturate(material.rows[tint].xyz);
        thing.tint = (uint)(t.x * 255.0 + 0.5) | (uint)(t.y * 255.0 + 0.5) << 8 | (uint)(t.z * 255.0 + 0.5) << 16;
        if (thing.holes != NOTHING)
        {
            Texture2D<float4> pattern = Pictures[NonUniformResourceIndex(thing.holes)];
            uint width, height, levels;
            pattern.GetDimensions(0, width, height, levels);
            float level = max(log2(float(max(width, height))) - 6.0, 0.0);
            uint solid = 0;
            for (uint i = 0; i < 64; i++)
                solid += pattern.SampleLevel(Wrap, float2(i & 7, i >> 3) / 8.0 + 0.0625, level).a >= thing.limit ? 1 : 0;
            thing.tint |= solid * 255 / 64 << 24;
        }
    }
    Things[index] = thing;
}
