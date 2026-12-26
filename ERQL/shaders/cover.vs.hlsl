// One triangle that covers the whole target.
#include "root.hlsli"

[RootSignature(ROOT)]
float4 main(uint i : SV_VertexID) : SV_Position
{
    return float4(i == 1 ? 3 : -1, i == 2 ? -3 : 1, 0, 1);
}
