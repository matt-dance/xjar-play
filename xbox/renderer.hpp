// SPDX-License-Identifier: GPL-3.0-only
#pragma once
#include "egui_painter.hpp"
#include "xjar_core.h"
#include <cstdint>
#include <d3d11_4.h>
#include <dxgi1_6.h>
#include <memory>
#include <utility>
#include <vector>
#include <winrt/base.h>

struct AVFrame;
class VideoDecoder;

// Pure D3D11 + DXGI renderer: single-pass zero-copy direct.hlsl + EguiPainter (SDR / HDR10 PQ).
class Renderer {
public:
    struct DrawResult {
        bool freshFrame = false;
        bool hdr = false;
        std::uint64_t decodedAtUs = 0;
        bool tearingActive = false;
    };

    Renderer();
    ~Renderer();
    Renderer(const Renderer&) = delete;
    Renderer& operator=(const Renderer&) = delete;

    winrt::com_ptr<ID3D11Device> device() const { return device_; }
    bool deviceLost() const noexcept { return device_ && FAILED(device_->GetDeviceRemovedReason()); }
    bool tearingSupported() const noexcept { return tearingSupported_; }
    bool hdrOutput() const noexcept { return hdrOutput_; }
    float width() const noexcept { return width_; }
    float height() const noexcept { return height_; }

    void attach(IUnknown* window, unsigned width, unsigned height);
    void resize(unsigned width, unsigned height);
    void notifyDisplayChanged() noexcept { hdrRetry_ = true; }
    void trim() noexcept;

    DrawResult draw(const XjarFrame& frame, VideoDecoder& decoder);

private:
    struct alignas(16) DirectConstants {
        float picture[2];
        float textureSize[2];
        std::uint32_t flags;
        float sdrWhite;
        float colorScale;
        float tonemap1;
        float tonemap2;
        float hlgPeak;
        float hlgGamma;
        float padding;
    };
    static_assert(sizeof(DirectConstants) == 48);

    void bindTargets();
    void setHdrOutput(bool enable);
    void applyHdrMetadata(const AVFrame* frame);
    void clearSrvCache() noexcept;
    DrawResult drawVideo(VideoDecoder& decoder, bool& fullViewport);

    winrt::com_ptr<ID3D11Device> device_;
    winrt::com_ptr<ID3D11DeviceContext> context_;
    winrt::com_ptr<IDXGISwapChain1> swapChain_;
    winrt::com_ptr<ID3D11RenderTargetView> target_;
    winrt::com_ptr<ID3D11VertexShader> directVs_;
    winrt::com_ptr<ID3D11PixelShader> directPs_;
    winrt::com_ptr<ID3D11Buffer> directCb_;
    winrt::com_ptr<ID3D11SamplerState> sampler_;
    std::unique_ptr<EguiPainter> egui_;

    HANDLE frameWaitable_ = nullptr;
    AVFrame* current_ = nullptr;
    ID3D11Texture2D* srvTexture_ = nullptr;
    std::vector<std::pair<winrt::com_ptr<ID3D11ShaderResourceView>, winrt::com_ptr<ID3D11ShaderResourceView>>> srvCache_;

    DirectConstants lastDirectCb_{};
    bool hasDirectCb_ = false;
    float width_ = 1920.0f;
    float height_ = 1080.0f;
    bool tearingSupported_ = false;
    bool hdrOutput_ = false;
    bool hdrRetry_ = true;
    bool hasHdrMeta_ = false;
    bool wasStreaming_ = false;
    bool viewFailed_ = false;
    bool tearingLogged_ = false;
    bool tearingFailedLogged_ = false;
    DXGI_HDR_METADATA_HDR10 lastHdrMeta_{};
};
