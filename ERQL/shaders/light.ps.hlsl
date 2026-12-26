// Puts the light from the rays into the game's light of the surroundings: added, times what was there. The first target is
// for rough surfaces, the second for shiny ones.
#include "root.hlsli"

Texture2D<float4> Light : register(t0);     // light, how much of the surroundings is open
Texture2D<float4> Mirror : register(t1);    // light, how much of the game's it replaces

cbuffer Numbers : register(b0)
{
    float Strength; // 0 without bounced light
    float Shine;    // how much closed surroundings darken what shiny surfaces show of them
    float Mirrors;  // 0 without reflections
};

struct Out
{
    float4 rough : SV_Target0;
    float4 shiny : SV_Target1;
};

[RootSignature(ROOT)]
Out main(float4 at : SV_Position)
{
    Out o;
    o.rough = float4(0, 0, 0, 1);
    float open = 1.0;
    if (Strength > 0.0)
    {
        float4 l = Light[uint2(at.xy)];
        o.rough = float4(l.rgb * Strength, l.a);
        open = lerp(1.0, saturate(l.a * 1.3), Shine);
    }
    float4 m = Mirrors > 0.0 ? Mirror[uint2(at.xy)] : 0.0;
    o.shiny = float4(m.rgb * m.a, open * (1.0 - m.a));
    return o;
}
