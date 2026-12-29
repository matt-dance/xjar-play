// SPDX-License-Identifier: GPL-3.0-only
#pragma once
#include <cstdint>
#include <d3d11.h>
#include <unordered_map>
#include <winrt/base.h>
#include "xjar_core.h"

class EguiPainter {
public:
    EguiPainter(ID3D11Device* device, ID3D11DeviceContext* context);
    ~EguiPainter();

    void applyTextures(const XjarFrame& frame);
    void draw(const XjarFrame& frame, ID3D11RenderTargetView* target, float width, float height, bool hdr10);
    void clearTextures() noexcept;

private:
    struct TextureEntry {
        winrt::com_ptr<ID3D11Texture2D> texture;
        winrt::com_ptr<ID3D11ShaderResourceView> srv;
        std::uint32_t width = 0;
        std::uint32_t height = 0;
    };

    void ensureVertexCapacity(std::size_t count);
    void ensureIndexCapacity(std::size_t count);

    ID3D11Device* device_;
    ID3D11DeviceContext* context_;
    winrt::com_ptr<ID3D11VertexShader> vs_;
    winrt::com_ptr<ID3D11PixelShader> ps_;
    winrt::com_ptr<ID3D11InputLayout> layout_;
    winrt::com_ptr<ID3D11Buffer> constants_;
    winrt::com_ptr<ID3D11Buffer> vb_;
    winrt::com_ptr<ID3D11Buffer> ib_;
    std::size_t vbCapacity_ = 0;
    std::size_t ibCapacity_ = 0;
    winrt::com_ptr<ID3D11BlendState> blend_;
    winrt::com_ptr<ID3D11RasterizerState> raster_;
    winrt::com_ptr<ID3D11SamplerState> sampler_;
    std::unordered_map<std::uint64_t, TextureEntry> textures_;
    float lastCbWidth_ = 0.0f;
    float lastCbHeight_ = 0.0f;
    bool lastCbHdr_ = false;
    bool hasCb_ = false;
};
