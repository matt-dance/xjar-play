// SPDX-License-Identifier: GPL-3.0-only
#include "egui_painter.hpp"
#include "egui_ps.h"
#include "egui_vs.h"
#include <algorithm>
#include <cstring>

using winrt::check_hresult;

namespace {
struct EguiConstants {
    float screenSize[2];
    float hdrMode;
    float sdrWhiteNits;
};
static_assert(sizeof(EguiConstants) == 16);
} // namespace

EguiPainter::EguiPainter(ID3D11Device* device, ID3D11DeviceContext* context)
    : device_(device), context_(context) {
    check_hresult(device_->CreateVertexShader(g_EguiVS, sizeof(g_EguiVS), nullptr, vs_.put()));
    check_hresult(device_->CreatePixelShader(g_EguiPS, sizeof(g_EguiPS), nullptr, ps_.put()));

    const D3D11_INPUT_ELEMENT_DESC elements[] = {
        {"POSITION", 0, DXGI_FORMAT_R32G32_FLOAT, 0, offsetof(XjarVertex, pos_x), D3D11_INPUT_PER_VERTEX_DATA, 0},
        {"TEXCOORD", 0, DXGI_FORMAT_R32G32_FLOAT, 0, offsetof(XjarVertex, uv_x), D3D11_INPUT_PER_VERTEX_DATA, 0},
        {"COLOR", 0, DXGI_FORMAT_R8G8B8A8_UNORM, 0, offsetof(XjarVertex, r), D3D11_INPUT_PER_VERTEX_DATA, 0},
    };
    check_hresult(device_->CreateInputLayout(
        elements, static_cast<UINT>(std::size(elements)), g_EguiVS, sizeof(g_EguiVS), layout_.put()));

    D3D11_BUFFER_DESC cb{};
    cb.ByteWidth = sizeof(EguiConstants);
    cb.Usage = D3D11_USAGE_DEFAULT;
    cb.BindFlags = D3D11_BIND_CONSTANT_BUFFER;
    check_hresult(device_->CreateBuffer(&cb, nullptr, constants_.put()));

    // Premultiplied alpha blend (matching egui Color32 and EguiPS HDR10 PQ output).
    D3D11_BLEND_DESC blend{};
    blend.RenderTarget[0].BlendEnable = TRUE;
    blend.RenderTarget[0].SrcBlend = D3D11_BLEND_ONE;
    blend.RenderTarget[0].DestBlend = D3D11_BLEND_INV_SRC_ALPHA;
    blend.RenderTarget[0].BlendOp = D3D11_BLEND_OP_ADD;
    blend.RenderTarget[0].SrcBlendAlpha = D3D11_BLEND_ONE;
    blend.RenderTarget[0].DestBlendAlpha = D3D11_BLEND_INV_SRC_ALPHA;
    blend.RenderTarget[0].BlendOpAlpha = D3D11_BLEND_OP_ADD;
    blend.RenderTarget[0].RenderTargetWriteMask = D3D11_COLOR_WRITE_ENABLE_ALL;
    check_hresult(device_->CreateBlendState(&blend, blend_.put()));

    D3D11_RASTERIZER_DESC raster{};
    raster.FillMode = D3D11_FILL_SOLID;
    raster.CullMode = D3D11_CULL_NONE;
    raster.ScissorEnable = TRUE;
    raster.DepthClipEnable = TRUE;
    check_hresult(device_->CreateRasterizerState(&raster, raster_.put()));

    D3D11_SAMPLER_DESC sampler{};
    sampler.Filter = D3D11_FILTER_MIN_MAG_MIP_LINEAR;
    sampler.AddressU = D3D11_TEXTURE_ADDRESS_CLAMP;
    sampler.AddressV = D3D11_TEXTURE_ADDRESS_CLAMP;
    sampler.AddressW = D3D11_TEXTURE_ADDRESS_CLAMP;
    sampler.MaxLOD = D3D11_FLOAT32_MAX;
    check_hresult(device_->CreateSamplerState(&sampler, sampler_.put()));
}

EguiPainter::~EguiPainter() { clearTextures(); }

void EguiPainter::clearTextures() noexcept { textures_.clear(); }

void EguiPainter::applyTextures(const XjarFrame& frame) {
    for (std::size_t i = 0; i < frame.textures_set_count; ++i) {
        const auto& delta = frame.textures_set[i];
        if (!delta.rgba_data || !delta.width || !delta.height) continue;
        const UINT rowPitch = delta.width * 4u;

        if (delta.is_partial) {
            auto it = textures_.find(delta.id);
            if (it != textures_.end() && it->second.texture &&
                delta.pos_x + delta.width <= it->second.width &&
                delta.pos_y + delta.height <= it->second.height) {
                D3D11_BOX box{delta.pos_x, delta.pos_y, 0, delta.pos_x + delta.width, delta.pos_y + delta.height, 1};
                context_->UpdateSubresource(it->second.texture.get(), 0, &box, delta.rgba_data, rowPitch, 0);
                continue;
            }
        }

        D3D11_TEXTURE2D_DESC desc{};
        desc.Width = delta.width;
        desc.Height = delta.height;
        desc.MipLevels = 1;
        desc.ArraySize = 1;
        desc.Format = DXGI_FORMAT_R8G8B8A8_UNORM;
        desc.SampleDesc.Count = 1;
        desc.Usage = D3D11_USAGE_DEFAULT;
        desc.BindFlags = D3D11_BIND_SHADER_RESOURCE;
        D3D11_SUBRESOURCE_DATA init{delta.rgba_data, rowPitch, 0};

        TextureEntry entry{};
        entry.width = delta.width;
        entry.height = delta.height;
        if (SUCCEEDED(device_->CreateTexture2D(&desc, &init, entry.texture.put())) &&
            SUCCEEDED(device_->CreateShaderResourceView(entry.texture.get(), nullptr, entry.srv.put()))) {
            textures_[delta.id] = std::move(entry);
        }
    }

    for (std::size_t i = 0; i < frame.textures_free_count; ++i) {
        textures_.erase(frame.textures_free[i]);
    }
}

void EguiPainter::ensureVertexCapacity(std::size_t count) {
    if (count <= vbCapacity_ && vb_) return;
    const std::size_t next = std::max<std::size_t>(count, std::max<std::size_t>(vbCapacity_ * 2, 4096));
    D3D11_BUFFER_DESC desc{};
    desc.ByteWidth = static_cast<UINT>(next * sizeof(XjarVertex));
    desc.Usage = D3D11_USAGE_DYNAMIC;
    desc.BindFlags = D3D11_BIND_VERTEX_BUFFER;
    desc.CPUAccessFlags = D3D11_CPU_ACCESS_WRITE;
    vb_ = nullptr;
    check_hresult(device_->CreateBuffer(&desc, nullptr, vb_.put()));
    vbCapacity_ = next;
}

void EguiPainter::ensureIndexCapacity(std::size_t count) {
    if (count <= ibCapacity_ && ib_) return;
    const std::size_t next = std::max<std::size_t>(count, std::max<std::size_t>(ibCapacity_ * 2, 8192));
    D3D11_BUFFER_DESC desc{};
    desc.ByteWidth = static_cast<UINT>(next * sizeof(std::uint32_t));
    desc.Usage = D3D11_USAGE_DYNAMIC;
    desc.BindFlags = D3D11_BIND_INDEX_BUFFER;
    desc.CPUAccessFlags = D3D11_CPU_ACCESS_WRITE;
    ib_ = nullptr;
    check_hresult(device_->CreateBuffer(&desc, nullptr, ib_.put()));
    ibCapacity_ = next;
}

void EguiPainter::draw(const XjarFrame& frame, ID3D11RenderTargetView* target, float width, float height, bool hdr10) {
    if (!target || frame.mesh_count == 0) return;

    std::size_t totalVerts = 0, totalIndices = 0;
    for (std::size_t i = 0; i < frame.mesh_count; ++i) {
        totalVerts += frame.meshes[i].vertex_count;
        totalIndices += frame.meshes[i].index_count;
    }
    if (!totalVerts || !totalIndices) return;

    ensureVertexCapacity(totalVerts);
    ensureIndexCapacity(totalIndices);

    D3D11_MAPPED_SUBRESOURCE mappedV{}, mappedI{};
    check_hresult(context_->Map(vb_.get(), 0, D3D11_MAP_WRITE_DISCARD, 0, &mappedV));
    check_hresult(context_->Map(ib_.get(), 0, D3D11_MAP_WRITE_DISCARD, 0, &mappedI));
    auto* vDst = static_cast<XjarVertex*>(mappedV.pData);
    auto* iDst = static_cast<std::uint32_t*>(mappedI.pData);
    for (std::size_t i = 0; i < frame.mesh_count; ++i) {
        const auto& m = frame.meshes[i];
        std::memcpy(vDst, m.vertices, m.vertex_count * sizeof(XjarVertex));
        std::memcpy(iDst, m.indices, m.index_count * sizeof(std::uint32_t));
        vDst += m.vertex_count;
        iDst += m.index_count;
    }
    context_->Unmap(vb_.get(), 0);
    context_->Unmap(ib_.get(), 0);

    if (!hasCb_ || lastCbWidth_ != width || lastCbHeight_ != height || lastCbHdr_ != hdr10) {
        const EguiConstants cb{{width, height}, hdr10 ? 1.0f : 0.0f, 203.0f};
        context_->UpdateSubresource(constants_.get(), 0, nullptr, &cb, 0, 0);
        lastCbWidth_ = width;
        lastCbHeight_ = height;
        lastCbHdr_ = hdr10;
        hasCb_ = true;
    }

    const D3D11_VIEWPORT vp{0, 0, width, height, 0, 1};
    const float blendFactor[4] = {0, 0, 0, 0};
    auto* cbPtr = constants_.get();
    auto* sampPtr = sampler_.get();
    const UINT stride = sizeof(XjarVertex), offset = 0;
    auto* vbPtr = vb_.get();

    context_->OMSetRenderTargets(1, &target, nullptr);
    context_->OMSetBlendState(blend_.get(), blendFactor, 0xffffffff);
    context_->OMSetDepthStencilState(nullptr, 0);
    context_->RSSetViewports(1, &vp);
    context_->RSSetState(raster_.get());
    context_->IASetInputLayout(layout_.get());
    context_->IASetPrimitiveTopology(D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
    context_->IASetVertexBuffers(0, 1, &vbPtr, &stride, &offset);
    context_->IASetIndexBuffer(ib_.get(), DXGI_FORMAT_R32_UINT, 0);
    context_->VSSetShader(vs_.get(), nullptr, 0);
    context_->VSSetConstantBuffers(0, 1, &cbPtr);
    context_->GSSetShader(nullptr, nullptr, 0);
    context_->HSSetShader(nullptr, nullptr, 0);
    context_->DSSetShader(nullptr, nullptr, 0);
    context_->PSSetShader(ps_.get(), nullptr, 0);
    context_->PSSetConstantBuffers(0, 1, &cbPtr);
    context_->PSSetSamplers(0, 1, &sampPtr);

    UINT baseVertex = 0, startIndex = 0;
    for (std::size_t i = 0; i < frame.mesh_count; ++i) {
        const auto& m = frame.meshes[i];
        auto it = textures_.find(m.texture_id);
        if (it != textures_.end() && it->second.srv) {
            const LONG left = static_cast<LONG>(std::clamp(m.clip_min_x, 0.0f, width));
            const LONG top = static_cast<LONG>(std::clamp(m.clip_min_y, 0.0f, height));
            const LONG right = static_cast<LONG>(std::clamp(m.clip_max_x, 0.0f, width));
            const LONG bottom = static_cast<LONG>(std::clamp(m.clip_max_y, 0.0f, height));
            if (right > left && bottom > top) {
                const D3D11_RECT scissor{left, top, right, bottom};
                context_->RSSetScissorRects(1, &scissor);
                auto* srv = it->second.srv.get();
                context_->PSSetShaderResources(0, 1, &srv);
                context_->DrawIndexed(m.index_count, startIndex, static_cast<INT>(baseVertex));
            }
        }
        baseVertex += m.vertex_count;
        startIndex += m.index_count;
    }

    ID3D11ShaderResourceView* none = nullptr;
    context_->PSSetShaderResources(0, 1, &none);
    context_->RSSetState(nullptr);
    context_->OMSetBlendState(nullptr, nullptr, 0xffffffff);
    context_->OMSetRenderTargets(0, nullptr, nullptr);
}
