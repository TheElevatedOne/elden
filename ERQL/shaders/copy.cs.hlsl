// Keeps the picture as it is before the menus are drawn over it.
#include "root.hlsli"

Texture2D<float4> From : register(t0);
RWTexture2D<unorm float4> To : register(u0);

[RootSignature(ROOT)]
[numthreads(8, 8, 1)]
void main(uint3 at : SV_DispatchThreadID)
{
    To[at.xy] = From[at.xy];
}
