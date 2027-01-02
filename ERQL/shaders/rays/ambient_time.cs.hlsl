// Adds this frame's ambient light to that of the previous frames. All of it is half as wide and high as the picture. Where there
// was no ray in this frame the light has a negative fourth part.
// How open a place is to what is close to it is kept beside the age. A single ray only says yes or no, and the game's own smoothing,
// made for four rays and for things that stand still, leaves so much of that noise that the shadow flickers on a head.
// P0: input, history, old ages, output. P1: most frames to keep, new ages, the game's texture for what is close to a surface.
// P2: which of 2 x 2 pixels it stands for, now and before.
#include "history.hlsli"

// How many rays count for what is close, and how many when the rays around say that it has moved: arms and hair always do.
static const float CLOSE_MOST = 8.0;
static const float CLOSE_MOVED = 4.0;

// In the form of the game's own rays: how open, and the distance as a half float in two bytes.
void Close(uint2 half_, float open, float distance)
{
    if (P1.z == NOTHING)
        return;
    RWTexture2D<float4> close = OutPictures[P1.z];
    uint h = f32tof16(min(distance, 60000.0));
    close[half_] = float4(open, (h >> 8) / 255.0, (h & 255) / 255.0, 0.0);
}

[RootSignature(ROOT)]
[numthreads(8, 8, 1)]
void main(uint2 half_ : SV_DispatchThreadID)
{
    int2 size = int2((Size + 1) / 2);
    if (any(int2(half_) >= size))
        return;
    Texture2D<float4> input = Pictures[P0.x];
    Texture2D<float4> history = Pictures[P0.y];
    RWTexture2D<float4> output = OutPictures[P0.w];
    Texture2D<float4> kept = Pictures[P0.z];
    RWTexture2D<float4> keep = OutPictures[P1.y];
    Texture2D<uint2> guides = Pairs[GuideMap];
    uint2 id = min(half_ * 2 + P2.xy, Size - 1);
    float4 now = input[half_];
    Guide g = UnpackGuide(guides[id]);
    if (g.distance > 9e7)
    {
        output[half_] = float4(0, 0, 0, 1);
        keep[half_] = float4(0, 1, 0, 0);
        Close(half_, 1.0, g.distance);
        return;
    }
    float open = now.a >= 2.0 ? 0.0 : 1.0;
    now.a -= now.a >= 2.0 ? 2.0 : 0.0;
    float4 mean = 0.0, square = 0.0;
    float rays = 0.0, opens = 0.0;
    for (int y = -2; y <= 2; y++)
        for (int x = -2; x <= 2; x++)
        {
            float4 s = input[clamp(int2(half_) + int2(x, y), 0, size - 1)];
            if (s.a < 0.0)
                continue;
            if (s.a >= 2.0)
                s.a -= 2.0;
            else
                opens += 1.0;
            mean += s;
            square += s * s;
            rays += 1.0;
        }
    mean /= max(rays, 1.0);
    opens = rays > 0.0 ? opens / rays : 1.0;
    float4 spread = sqrt(max(square / max(rays, 1.0) - mean * mean, 0.0));

    Past past = LookBack(half_, P2.xy, P2.zw, g, P0.z);
    bool fresh = now.a >= 0.0;
    float age = 0.0;
    if (past.weight > 0.05)
    {
        float4 old = 0.0;
        float was = 0.0;
        for (uint i = 0; i < 4; i++)
            if (past.weights[i] > 0.0)
            {
                int2 q = past.corner + int2(i & 1, i >> 1);
                old += history[q] * past.weights[i];
                was += kept[q].y * past.weights[i];
            }
        old /= past.weight;
        was /= past.weight;
        // Rays of a single frame are too few to judge the old value by, unless it is far off.
        float4 slack = spread * 2.0 + float4(0.02 * White().xxx, 0.02);
        old = clamp(old, mean - slack, mean + slack);
        age = min(past.age + (fresh ? 1.0 : 0.0), P1.x);
        now = fresh ? lerp(old, now, 1.0 / (age + 1.0)) : old;
        // For how open it is: what these few rays can't rule out (Wilson's interval, two spreads wide). Around their mean alone it
        // would get too bright or too dark wherever all of them say the same by chance.
        float middle = (opens * rays + 2.0) / (rays + 4.0);
        float wide = 2.0 / (rays + 4.0) * sqrt(rays * opens * (1.0 - opens) + 1.0);
        float likely = clamp(was, middle - wide, middle + wide);
        open = fresh ? lerp(likely, open, 1.0 / (min(age, likely == was ? CLOSE_MOST : CLOSE_MOVED) + 1.0)) : likely;
    }
    else
    {
        now = fresh ? lerp(now, mean, 0.7) : mean;
        open = opens;
    }
    output[half_] = now;
    keep[half_] = float4(age, open, 0, 0);
    Close(half_, open, g.distance);
}
