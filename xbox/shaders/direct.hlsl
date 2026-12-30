// SPDX-License-Identifier: GPL-3.0-only
// Zero-copy NV12 / P010 video presenter adapted from Nightjar's direct.hlsl (GPL-3.0).
// Supports BT.601/709/2020 color conversion, native Xbox HDR10 PQ passthrough, PQ/HLG-to-SDR
// tone mapping, and 4x4 ordered dithering for 8-bit SDR output.

Texture2DArray<float> luma : register(t0);
Texture2DArray<float2> chroma : register(t1);
SamplerState linearClamp : register(s0);

cbuffer Draw : register(b0) {
    float2 picture; float2 textureSize;
    uint flags; float sdrWhite; float colorScale; float tonemap1;
    float tonemap2; float hlgPeak; float hlgGamma; float padding;
};

// flags: bit 0 10-bit, bit 1 full range, bits 2-3 matrix (0 BT.601, 1 BT.709, 2 BT.2020),
// bit 4 PQ, bit 5 linear (scRGB) output, bit 6 tone map, bit 7 HLG, bit 8 chroma centred between
// two luma columns, bit 9 8-bit ordered dither on sRGB output, bit 10 native HDR10 PQ passthrough,
// bit 11 Catmull-Rom luma upscaling.
bool flag(uint bit) { return (flags >> bit & 1) != 0; }

static const float bayer[16] = { 0, 8, 2, 10, 12, 4, 14, 6, 3, 11, 1, 9, 15, 7, 13, 5 };
float orderedDither(float2 position) {
    uint2 p = uint2(position) & 3;
    return (bayer[p.y * 4 + p.x] + 0.5) / 16.0;
}

float4 vertex(uint id : SV_VertexID, out float2 uv : TEXCOORD0) : SV_Position {
    float2 p = float2((id << 1) & 2, id & 2);
    uv = p * picture / textureSize;
    return float4(p * float2(2, -2) + float2(-1, 1), 0, 1);
}

float3 rgbOf(float y, float2 c) {
    bool ten = flag(0);
    bool full = flag(1);
    uint matrixKind = flags >> 2 & 3;
    float scale = ten ? 65535.0 / 64 : 255;
    float factor = ten ? 4 : 1;
    float maximum = ten ? 1023 : 255;
    float luma = (y * scale - (full ? 0 : 16 * factor)) / (full ? maximum : 219 * factor);
    float2 uv = (c * scale - 128 * factor) / (full ? maximum : 224 * factor);
    float3 k = matrixKind == 2 ? float3(0.2627, 0.6780, 0.0593) :
               matrixKind == 0 ? float3(0.299, 0.587, 0.114) : float3(0.2126, 0.7152, 0.0722);
    float r = luma + 2 * (1 - k.r) * uv.y;
    float b = luma + 2 * (1 - k.b) * uv.x;
    return float3(r, (luma - k.r * r - k.b * b) / k.g, b);
}

float3 pqToNits(float3 v) {
    float3 p = pow(abs(v), 1.0 / 78.84375);
    return 10000.0 * pow(max(p - 0.8359375, 0) / (18.8515625 - 18.6875 * p), 1.0 / 0.1593017578125);
}

float3 hlgToNits(float3 v) {
    float3 scene = v <= 0.5 ? v * v / 3 : (exp((v - 0.55991073) / 0.17883277) + 0.28466892) / 12;
    float luma = dot(scene, float3(0.2627, 0.6780, 0.0593));
    return luma > 0 ? hlgPeak * pow(luma, hlgGamma - 1) * scene : 0;
}

float srgbToLinear(float v) { return v <= 0.04045 ? v / 12.92 : pow(abs(v + 0.055) / 1.055, 2.4); }
float srgbFromLinear(float v) { return v <= 0.0031308 ? v * 12.92 : pow(abs(v), 1.0 / 2.4) * 1.055 - 0.055; }

static const float3x3 bt2020To709 = {
    { 1.660496, -0.587656, -0.072840 },
    { -0.124547, 1.132895, -0.008348 },
    { -0.018154, -0.100597, 1.118751 }
};

float3 bt2020SdrToLinear709(float3 v) {
    v = saturate(v);
    float3 lin = lerp(pow(abs((v + 0.0992968268) / 1.0992968268), 1.0 / 0.45), v / 4.5, step(v, 0.081242858));
    return mul(bt2020To709, lin);
}

// Catmull-Rom from nine bilinear taps, clamped to the four texels around the sample so edges get
// steeper without halos. The eye resolves detail in luma, so chroma stays bilinear.
float upscaledLuma(float2 uv) {
    float2 at = uv * textureSize;
    float2 centre = floor(at - 0.5) + 0.5;
    float2 f = at - centre;
    float2 w0 = f * (-0.5 + f * (1.0 - 0.5 * f));
    float2 w1 = 1.0 + f * f * (-2.5 + 1.5 * f);
    float2 w2 = f * (0.5 + f * (2.0 - 1.5 * f));
    float2 w3 = f * f * (-0.5 + 0.5 * f);
    float2 w12 = w1 + w2;
    float2 low = 0.5, high = picture - 0.5;
    float2 p0 = clamp(centre - 1.0, low, high) / textureSize;
    float2 p12 = clamp(centre + w2 / w12, low, high) / textureSize;
    float2 p3 = clamp(centre + 2.0, low, high) / textureSize;
    float sum =
        (luma.SampleLevel(linearClamp, float3(p0.x, p0.y, 0), 0) * w0.x +
         luma.SampleLevel(linearClamp, float3(p12.x, p0.y, 0), 0) * w12.x +
         luma.SampleLevel(linearClamp, float3(p3.x, p0.y, 0), 0) * w3.x) * w0.y +
        (luma.SampleLevel(linearClamp, float3(p0.x, p12.y, 0), 0) * w0.x +
         luma.SampleLevel(linearClamp, float3(p12.x, p12.y, 0), 0) * w12.x +
         luma.SampleLevel(linearClamp, float3(p3.x, p12.y, 0), 0) * w3.x) * w12.y +
        (luma.SampleLevel(linearClamp, float3(p0.x, p3.y, 0), 0) * w0.x +
         luma.SampleLevel(linearClamp, float3(p12.x, p3.y, 0), 0) * w12.x +
         luma.SampleLevel(linearClamp, float3(p3.x, p3.y, 0), 0) * w3.x) * w3.y;
    float2 corner = clamp(centre + 0.5, 1.0, picture - 1.0) / textureSize;
    float4 around = luma.Gather(linearClamp, float3(corner, 0));
    float2 lowest = min(around.xy, around.zw), highest = max(around.xy, around.zw);
    return clamp(sum, min(lowest.x, lowest.y), max(highest.x, highest.y));
}

float4 draw(float4 position : SV_Position, float2 uv : TEXCOORD0) : SV_Target {
    // Keep bilinear taps inside the visible picture: decoder surfaces are padded vertically.
    float2 lumaAt = clamp(uv, 0.5 / textureSize, (picture - 0.5) / textureSize);
    float2 chromaAt = clamp(uv + float2(flag(8) ? 0 : 0.5 / textureSize.x, 0), 1.0 / textureSize,
                            (picture - 1.0) / textureSize);
    float y;
    [branch] if (flag(11)) y = upscaledLuma(uv);
    else y = luma.SampleLevel(linearClamp, float3(lumaAt, 0), 0);
    float3 rgb = rgbOf(y, chroma.Sample(linearClamp, float3(chromaAt, 0)));
    if (flag(10)) {
        rgb = saturate(rgb);
    } else if (flag(4) || flag(7)) {
        [branch] if (flag(7)) rgb = hlgToNits(saturate(rgb));
        else rgb = pqToNits(saturate(rgb));
        rgb /= sdrWhite;
        if (flag(6)) {
            float peak = max(rgb.r, max(rgb.g, rgb.b));
            if (peak > 0) rgb *= (1 + tonemap1 * peak) / (1 + tonemap2 * peak);
        }
        rgb = mul(bt2020To709, rgb) * colorScale;
        if (!flag(5)) {
            rgb = saturate(float3(srgbFromLinear(rgb.r), srgbFromLinear(rgb.g), srgbFromLinear(rgb.b)));
        }
    } else {
        rgb = saturate(rgb);
        if ((flags >> 2 & 3) == 2) {
            rgb = bt2020SdrToLinear709(rgb) * colorScale;
            if (!flag(5)) {
                rgb = saturate(float3(srgbFromLinear(rgb.r), srgbFromLinear(rgb.g), srgbFromLinear(rgb.b)));
            }
        } else {
            if (flag(5)) rgb = float3(srgbToLinear(rgb.r), srgbToLinear(rgb.g), srgbToLinear(rgb.b));
            rgb *= colorScale;
        }
    }
    if (!flag(5) && flag(9)) {
        rgb = saturate(rgb + (orderedDither(position.xy) - 0.5) / 255.0);
    }
    return float4(rgb, 1);
}
