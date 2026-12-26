// Keeps the picture as it is before the menus are drawn over it. A draw and not a compute shader, because the game has the
// picture ready for draws at that moment. For anything else it would have to change state, and which state it is in is only
// known to the game.
#include "root.hlsli"

Texture2D<float4> From : register(t0);

[RootSignature(ROOT)]
float4 main(float4 position : SV_Position) : SV_Target
{
    return From[int2(position.xy)];
}
