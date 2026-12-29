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

// Pure D3D11 + DXGI renderer: Nightjar direct.hlsl + upscale.hlsl (FSR1/SGSR1) + EguiPainter (SDR/HDR10 PQ).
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
    void bindTargets();
    void setHdrOutput(bool enable);
    void applyHdrMetadata(const AVFrame* frame);
    void clearSrvCache() noexcept;
    void releaseUpscaleTargets() noexcept;
    void ensureUpscaleTarget(winrt::com_ptr<ID3D11Texture2D>& tex,
                             winrt::com_ptr<ID3D11RenderTargetView>& rtv,
                             winrt::com_ptr<ID3D11ShaderResourceView>& srv,
                             unsigned w, unsigned h, DXGI_FORMAT fmt);
    DrawResult drawVideo(const XjarFrame& frame, VideoDecoder& decoder, bool& fullViewport);

    winrt::com_ptr<ID3D11Device> device_;
    winrt::com_ptr<ID3D11DeviceContext> context_;
    winrt::com_ptr<IDXGISwapChain1> swapChain_;
    winrt::com_ptr<ID3D11RenderTargetView> target_;
    winrt::com_ptr<ID3D11VertexShader> directVs_;
    winrt::com_ptr<ID3D11PixelShader> directPs_;
    winrt::com_ptr<ID3D11Buffer> directCb_;
    winrt::com_ptr<ID3D11VertexShader> upscaleVs_;
    winrt::com_ptr<ID3D11PixelShader> upscalePs_;
    winrt::com_ptr<ID3D11Buffer> upscaleCb_;
    winrt::com_ptr<ID3D11SamplerState> sampler_;
    std::unique_ptr<EguiPainter> egui_;

    // Optional intermediate surfaces for FSR1 (EASU -> RCAS) and SGSR1 upscaling.
    winrt::com_ptr<ID3D11Texture2D> stageTex_;
    winrt::com_ptr<ID3D11RenderTargetView> stageRtv_;
    winrt::com_ptr<ID3D11ShaderResourceView> stageSrv_;
    winrt::com_ptr<ID3D11Texture2D> easuTex_;
    winrt::com_ptr<ID3D11RenderTargetView> easuRtv_;
    winrt::com_ptr<ID3D11ShaderResourceView> easuSrv_;

    HANDLE frameWaitable_ = nullptr;
    AVFrame* current_ = nullptr;
    ID3D11Texture2D* srvTexture_ = nullptr;
    std::vector<std::pair<winrt::com_ptr<ID3D11ShaderResourceView>, winrt::com_ptr<ID3D11ShaderResourceView>>> srvCache_;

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
