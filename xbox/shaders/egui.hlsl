// SPDX-License-Identifier: GPL-3.0-only
// D3D11 egui mesh renderer supporting both SDR (BGRA8) and direct HDR10 PQ (R10G10B10A2 BT.2020)
// output, adapted from Nightjar's ui_pq.hlsl.

cbuffer EguiConstants : register(b0) {
    float2 screenSize;
    float hdrMode;      // 0 = SDR sRGB output, 1 = HDR10 BT.2020 PQ output
    float sdrWhiteNits; // Reference white for UI in HDR10 (default 203.0 nits per ITU-R BT.2408)
};

Texture2D<float4> eguiTex : register(t0);
SamplerState linearClamp : register(s0);

struct VsIn {
    float2 pos : POSITION;
    float2 uv  : TEXCOORD0;
    float4 col : COLOR0;
};

struct PsIn {
    float4 pos : SV_POSITION;
    float2 uv  : TEXCOORD0;
    float4 col : COLOR0;
};

PsIn EguiVS(VsIn v) {
    PsIn o;
    o.pos = float4(
        (v.pos.x / max(screenSize.x, 1.0)) * 2.0 - 1.0,
        1.0 - (v.pos.y / max(screenSize.y, 1.0)) * 2.0,
        0.0,
        1.0
    );
    o.uv = v.uv;
    o.col = v.col;
    return o;
}

float3 srgbToLinear(float3 c) {
    return (c <= 0.04045) ? (c / 12.92) : pow(max((c + 0.055) / 1.055, 1e-7), 2.4);
}

float3 rec709To2020(float3 c) {
    return float3(
        dot(c, float3(0.6274040, 0.3292820, 0.0433136)),
        dot(c, float3(0.0690970, 0.9195400, 0.0113612)),
        dot(c, float3(0.0163916, 0.0880132, 0.8955950))
    );
}

float3 linearToPq(float3 l) {
    const float m1 = 2610.0 / 16384.0;
    const float m2 = 2523.0 / 4096.0 * 128.0;
    const float c1 = 3424.0 / 4096.0;
    const float c2 = 2413.0 / 4096.0 * 32.0;
    const float c3 = 2392.0 / 4096.0 * 32.0;
    float3 lm = pow(max(l, 1e-12), m1);
    return pow(max((c1 + c2 * lm) / (1.0 + c3 * lm), 1e-12), m2);
}

float4 EguiPS(PsIn input) : SV_TARGET {
    // egui vertices and RGBA8 textures carry premultiplied sRGB alpha.
    float4 color = eguiTex.Sample(linearClamp, input.uv) * input.col;
    if (hdrMode < 0.5) {
        return color;
    }
    float alpha = saturate(color.a);
    if (alpha <= 0.0005) {
        discard;
    }
    float3 srgb = saturate(color.rgb / max(alpha, 1e-5));
    float3 linear2020 = max(rec709To2020(srgbToLinear(srgb)), 0.0) * (sdrWhiteNits / 10000.0);
    float3 pq = linearToPq(linear2020);
    return float4(pq * alpha, alpha);
}
