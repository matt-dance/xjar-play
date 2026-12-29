// SPDX-License-Identifier: GPL-3.0-only
// Pure D3D11 presenter combining xnow-play's proven Xbox DXGI/HDR10/VRR swapchain with
// Nightjar's direct.hlsl, upscale.hlsl (FSR1 / SGSR1), and direct-to-PQ EguiPainter.
#include "renderer.hpp"
#include "diagnostics.hpp"
#include "direct_ps.h"
#include "direct_vs.h"
#include "upscale_ps.h"
#include "upscale_vs.h"
#include "video_decoder.hpp"
#include <algorithm>
#include <cmath>
#include <cstdio>
#include <cstring>

extern "C" {
#include <libavutil/frame.h>
#include <libavutil/mastering_display_metadata.h>
}

using winrt::check_hresult;
using winrt::com_ptr;

namespace {
struct alignas(16) DirectConstants {
    float picture[2];
    float textureSize[2];
    float unused;
    std::uint32_t flags;
    float sdrWhite;
    float colorScale;
    float tonemap1;
    float tonemap2;
    float hlgPeak;
    float hlgGamma;
    float warp[4];
    float warpLens[4];
    float warpV2[4];
};
static_assert(sizeof(DirectConstants) == 96);

struct alignas(16) UpscaleConstants {
    float inputSize[2];
    float outputSize[2];
    float edgeSharpness;
    float sharpness;
    std::uint32_t mode;
    float padding;
};
static_assert(sizeof(UpscaleConstants) == 32);

bool isHdr10Frame(const AVFrame& frame, const D3D11_TEXTURE2D_DESC& surface) noexcept {
    if (frame.color_trc == AVCOL_TRC_SMPTE2084) return true;
    return surface.Format == DXGI_FORMAT_P010 &&
           frame.color_trc == AVCOL_TRC_UNSPECIFIED &&
           frame.color_primaries == AVCOL_PRI_BT2020 &&
           (frame.colorspace == AVCOL_SPC_BT2020_NCL || frame.colorspace == AVCOL_SPC_BT2020_CL);
}

UINT16 chromaCoord(AVRational v, UINT16 fallback) noexcept {
    if (v.den <= 0 || v.num <= 0) return fallback;
    const double scaled = static_cast<double>(v.num) / v.den * 50000.0;
    return static_cast<UINT16>(std::clamp(scaled + 0.5, 0.0, 65535.0));
}

DXGI_HDR_METADATA_HDR10 hdrMetadataFor(const AVFrame* frame) noexcept {
    DXGI_HDR_METADATA_HDR10 m{};
    m.RedPrimary[0] = 35400;   m.RedPrimary[1] = 14600;
    m.GreenPrimary[0] = 8500;  m.GreenPrimary[1] = 39850;
    m.BluePrimary[0] = 6550;   m.BluePrimary[1] = 2300;
    m.WhitePoint[0] = 15635;   m.WhitePoint[1] = 16450;
    m.MaxMasteringLuminance = 1000;
    m.MinMasteringLuminance = 50;
    m.MaxContentLightLevel = 1000;
    m.MaxFrameAverageLightLevel = 400;
    if (!frame) return m;
    if (const auto* sd = av_frame_get_side_data(frame, AV_FRAME_DATA_MASTERING_DISPLAY_METADATA);
        sd && sd->size >= sizeof(AVMasteringDisplayMetadata)) {
        const auto* md = reinterpret_cast<const AVMasteringDisplayMetadata*>(sd->data);
        if (md->has_primaries) {
            m.RedPrimary[0] = chromaCoord(md->display_primaries[0][0], m.RedPrimary[0]);
            m.RedPrimary[1] = chromaCoord(md->display_primaries[0][1], m.RedPrimary[1]);
            m.GreenPrimary[0] = chromaCoord(md->display_primaries[1][0], m.GreenPrimary[0]);
            m.GreenPrimary[1] = chromaCoord(md->display_primaries[1][1], m.GreenPrimary[1]);
            m.BluePrimary[0] = chromaCoord(md->display_primaries[2][0], m.BluePrimary[0]);
            m.BluePrimary[1] = chromaCoord(md->display_primaries[2][1], m.BluePrimary[1]);
            m.WhitePoint[0] = chromaCoord(md->white_point[0], m.WhitePoint[0]);
            m.WhitePoint[1] = chromaCoord(md->white_point[1], m.WhitePoint[1]);
        }
        if (md->has_luminance) {
            if (md->max_luminance.den > 0 && md->max_luminance.num > 0) {
                m.MaxMasteringLuminance = static_cast<UINT>(std::clamp(
                    static_cast<double>(md->max_luminance.num) / md->max_luminance.den + 0.5, 1.0, 10000.0));
            }
            if (md->min_luminance.den > 0 && md->min_luminance.num >= 0) {
                m.MinMasteringLuminance = static_cast<UINT>(std::clamp(
                    static_cast<double>(md->min_luminance.num) / md->min_luminance.den * 10000.0 + 0.5, 0.0, 1000000.0));
            }
        }
    }
    if (const auto* sd = av_frame_get_side_data(frame, AV_FRAME_DATA_CONTENT_LIGHT_LEVEL);
        sd && sd->size >= sizeof(AVContentLightMetadata)) {
        const auto* cll = reinterpret_cast<const AVContentLightMetadata*>(sd->data);
        if (cll->MaxCLL) m.MaxContentLightLevel = static_cast<UINT16>(std::min<unsigned>(cll->MaxCLL, 10000u));
        if (cll->MaxFALL) m.MaxFrameAverageLightLevel = static_cast<UINT16>(std::min<unsigned>(cll->MaxFALL, 10000u));
    }
    return m;
}

DirectConstants buildDirectConstants(const AVFrame& frame, const D3D11_TEXTURE2D_DESC& surface,
                                     bool hdr10Stream, bool hdr10Swapchain) noexcept {
    DirectConstants c{};
    c.picture[0] = static_cast<float>(frame.width);
    c.picture[1] = static_cast<float>(frame.height);
    c.textureSize[0] = static_cast<float>(surface.Width);
    c.textureSize[1] = static_cast<float>(surface.Height);

    const bool ten = surface.Format == DXGI_FORMAT_P010;
    const bool full = frame.color_range == AVCOL_RANGE_JPEG;
    const bool bt2020 = hdr10Stream || frame.colorspace == AVCOL_SPC_BT2020_NCL ||
                        frame.colorspace == AVCOL_SPC_BT2020_CL;
    const bool sd = !bt2020 && (frame.colorspace == AVCOL_SPC_BT470BG || frame.colorspace == AVCOL_SPC_SMPTE170M);
    const std::uint32_t matrixKind = bt2020 ? 2u : (sd ? 0u : 1u);
    const bool hlg = frame.color_trc == AVCOL_TRC_ARIB_STD_B67;

    std::uint32_t flags = 0;
    if (ten) flags |= (1u << 0);
    if (full) flags |= (1u << 1);
    flags |= (matrixKind << 2);
    if (hdr10Stream && hdr10Swapchain) {
        // Native Xbox HDR10 PQ BT.2020 passthrough into R10G10B10A2_UNORM swapchain.
        flags |= (1u << 10);
    } else if (hdr10Stream) {
        // Tone-map PQ BT.2020 stream to SDR sRGB BT.709 when TV is SDR.
        flags |= (1u << 4) | (1u << 6) | (1u << 9);
    } else if (hlg) {
        flags |= (1u << 7) | (1u << 6) | (1u << 9);
    } else if (!hdr10Swapchain) {
        flags |= (1u << 9); // subtle 4x4 ordered dither on 8-bit SDR output
    }
    c.flags = flags;
    c.sdrWhite = 200.0f;
    c.colorScale = 1.0f;
    // Extended Reinhard tone-map parameters mapping 1000-nit peak (5.0x SDR white) to 1.0.
    constexpr float lMax = 5.0f;
    c.tonemap1 = 1.0f / (lMax * lMax);
    c.tonemap2 = 1.0f;
    c.hlgPeak = 1000.0f;
    c.hlgGamma = 1.2f;
    c.warpLens[2] = 1.0f;
    c.warpLens[3] = 1.0f;
    return c;
}
} // namespace

Renderer::Renderer() {
    const D3D_FEATURE_LEVEL levels[] = {
        D3D_FEATURE_LEVEL_11_1,
        D3D_FEATURE_LEVEL_11_0,
    };
    D3D_FEATURE_LEVEL level{};
    check_hresult(D3D11CreateDevice(
        nullptr,
        D3D_DRIVER_TYPE_HARDWARE,
        nullptr,
        D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
        levels,
        static_cast<UINT>(std::size(levels)),
        D3D11_SDK_VERSION,
        device_.put(),
        &level,
        context_.put()));
    device_.as<ID3D11Multithread>()->SetMultithreadProtected(TRUE);

    char note[64];
    std::snprintf(note, sizeof(note), "D3D11 feature level 0x%04x", static_cast<unsigned>(level));
    xjar::logNote(note);

    check_hresult(device_->CreateVertexShader(g_DirectVS, sizeof(g_DirectVS), nullptr, directVs_.put()));
    check_hresult(device_->CreatePixelShader(g_DirectPS, sizeof(g_DirectPS), nullptr, directPs_.put()));
    check_hresult(device_->CreateVertexShader(g_UpscaleVS, sizeof(g_UpscaleVS), nullptr, upscaleVs_.put()));
    check_hresult(device_->CreatePixelShader(g_UpscalePS, sizeof(g_UpscalePS), nullptr, upscalePs_.put()));

    D3D11_BUFFER_DESC cb{};
    cb.ByteWidth = sizeof(DirectConstants);
    cb.Usage = D3D11_USAGE_DEFAULT;
    cb.BindFlags = D3D11_BIND_CONSTANT_BUFFER;
    check_hresult(device_->CreateBuffer(&cb, nullptr, directCb_.put()));

    cb.ByteWidth = sizeof(UpscaleConstants);
    check_hresult(device_->CreateBuffer(&cb, nullptr, upscaleCb_.put()));

    D3D11_SAMPLER_DESC sampler{};
    sampler.Filter = D3D11_FILTER_MIN_MAG_MIP_LINEAR;
    sampler.AddressU = sampler.AddressV = sampler.AddressW = D3D11_TEXTURE_ADDRESS_CLAMP;
    sampler.MaxLOD = D3D11_FLOAT32_MAX;
    check_hresult(device_->CreateSamplerState(&sampler, sampler_.put()));

    egui_ = std::make_unique<EguiPainter>(device_.get(), context_.get());
}

Renderer::~Renderer() {
    clearSrvCache();
    releaseUpscaleTargets();
    av_frame_free(&current_);
    egui_.reset();
    target_ = nullptr;
    swapChain_ = nullptr;
    if (context_) {
        context_->ClearState();
        context_->Flush();
    }
    if (frameWaitable_) {
        CloseHandle(frameWaitable_);
        frameWaitable_ = nullptr;
    }
}

void Renderer::clearSrvCache() noexcept {
    srvCache_.clear();
    srvTexture_ = nullptr;
}

void Renderer::releaseUpscaleTargets() noexcept {
    stageSrv_ = nullptr;
    stageRtv_ = nullptr;
    stageTex_ = nullptr;
    easuSrv_ = nullptr;
    easuRtv_ = nullptr;
    easuTex_ = nullptr;
}

void Renderer::ensureUpscaleTarget(com_ptr<ID3D11Texture2D>& tex,
                                   com_ptr<ID3D11RenderTargetView>& rtv,
                                   com_ptr<ID3D11ShaderResourceView>& srv,
                                   unsigned w, unsigned h, DXGI_FORMAT fmt) {
    if (tex) {
        D3D11_TEXTURE2D_DESC d{};
        tex->GetDesc(&d);
        if (d.Width == w && d.Height == h && d.Format == fmt && rtv && srv) return;
    }
    srv = nullptr;
    rtv = nullptr;
    tex = nullptr;
    D3D11_TEXTURE2D_DESC d{};
    d.Width = w;
    d.Height = h;
    d.MipLevels = 1;
    d.ArraySize = 1;
    d.Format = fmt;
    d.SampleDesc.Count = 1;
    d.Usage = D3D11_USAGE_DEFAULT;
    d.BindFlags = D3D11_BIND_RENDER_TARGET | D3D11_BIND_SHADER_RESOURCE;
    check_hresult(device_->CreateTexture2D(&d, nullptr, tex.put()));
    check_hresult(device_->CreateRenderTargetView(tex.get(), nullptr, rtv.put()));
    check_hresult(device_->CreateShaderResourceView(tex.get(), nullptr, srv.put()));
}

void Renderer::attach(IUnknown* window, unsigned width, unsigned height) {
    width_ = static_cast<float>(width);
    height_ = static_cast<float>(height);
    const auto dxgi = device_.as<IDXGIDevice1>();
    com_ptr<IDXGIAdapter> adapter;
    com_ptr<IDXGIFactory2> factory;
    check_hresult(dxgi->GetAdapter(adapter.put()));
    check_hresult(adapter->GetParent(__uuidof(IDXGIFactory2), factory.put_void()));

    tearingSupported_ = false;
    hdrOutput_ = false;
    hdrRetry_ = true;
    hasHdrMeta_ = false;
    if (auto factory5 = factory.try_as<IDXGIFactory5>()) {
        BOOL allow = FALSE;
        if (SUCCEEDED(factory5->CheckFeatureSupport(DXGI_FEATURE_PRESENT_ALLOW_TEARING, &allow, sizeof(allow))) && allow) {
            tearingSupported_ = true;
        }
    }

    DXGI_SWAP_CHAIN_DESC1 desc{};
    desc.Width = width;
    desc.Height = height;
    desc.Format = DXGI_FORMAT_B8G8R8A8_UNORM;
    desc.SampleDesc.Count = 1;
    desc.BufferUsage = DXGI_USAGE_RENDER_TARGET_OUTPUT;
    desc.BufferCount = 2;
    desc.Scaling = DXGI_SCALING_STRETCH;
    desc.SwapEffect = DXGI_SWAP_EFFECT_FLIP_DISCARD;
    desc.AlphaMode = DXGI_ALPHA_MODE_IGNORE;
    desc.Flags = DXGI_SWAP_CHAIN_FLAG_FRAME_LATENCY_WAITABLE_OBJECT |
                 (tearingSupported_ ? DXGI_SWAP_CHAIN_FLAG_ALLOW_TEARING : 0);

    HRESULT hr = factory->CreateSwapChainForCoreWindow(device_.get(), window, &desc, nullptr, swapChain_.put());
    if (FAILED(hr) && tearingSupported_) {
        tearingSupported_ = false;
        desc.Flags = DXGI_SWAP_CHAIN_FLAG_FRAME_LATENCY_WAITABLE_OBJECT;
        hr = factory->CreateSwapChainForCoreWindow(device_.get(), window, &desc, nullptr, swapChain_.put());
    }
    if (FAILED(hr)) {
        desc.BufferCount = 3;
        desc.Flags = 0;
        hr = factory->CreateSwapChainForCoreWindow(device_.get(), window, &desc, nullptr, swapChain_.put());
    }
    check_hresult(hr);

    if (auto sc2 = swapChain_.try_as<IDXGISwapChain2>()) {
        if (SUCCEEDED(sc2->SetMaximumFrameLatency(1))) {
            frameWaitable_ = sc2->GetFrameLatencyWaitableObject();
        }
    }
    check_hresult(dxgi->SetMaximumFrameLatency(1));

    char note[96];
    std::snprintf(note, sizeof(note), "DXGI swapchain buffers=%u waitable=%d tearing=%d",
        desc.BufferCount, frameWaitable_ ? 1 : 0, tearingSupported_ ? 1 : 0);
    xjar::logNote(note);
    bindTargets();
}

void Renderer::resize(unsigned width, unsigned height) {
    if (target_ && static_cast<unsigned>(width_) == width && static_cast<unsigned>(height_) == height) return;
    DXGI_SWAP_CHAIN_DESC1 desc{};
    check_hresult(swapChain_->GetDesc1(&desc));
    context_->OMSetRenderTargets(0, nullptr, nullptr);
    target_ = nullptr;
    releaseUpscaleTargets();
    context_->ClearState();
    context_->Flush();
    check_hresult(swapChain_->ResizeBuffers(0, width, height, DXGI_FORMAT_UNKNOWN, desc.Flags));
    bindTargets();
    width_ = static_cast<float>(width);
    height_ = static_cast<float>(height);
    hdrRetry_ = true;
}

void Renderer::setHdrOutput(bool enable) {
    if (enable == hdrOutput_) return;
    if (enable && !hdrRetry_) return;
    auto sc3 = swapChain_.try_as<IDXGISwapChain3>();
    if (!sc3) {
        hdrRetry_ = false;
        return;
    }
    if (enable) {
        UINT support = 0;
        if (FAILED(sc3->CheckColorSpaceSupport(DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020, &support)) ||
            !(support & DXGI_SWAP_CHAIN_COLOR_SPACE_SUPPORT_FLAG_PRESENT)) {
            hdrRetry_ = false;
            xjar::logNote("RENDER HDR10 color space not available yet; waiting for HDMI switch");
            return;
        }
    }
    DXGI_SWAP_CHAIN_DESC1 desc{};
    check_hresult(swapChain_->GetDesc1(&desc));
    context_->OMSetRenderTargets(0, nullptr, nullptr);
    target_ = nullptr;
    releaseUpscaleTargets();
    context_->ClearState();
    context_->Flush();

    const DXGI_FORMAT format = enable ? DXGI_FORMAT_R10G10B10A2_UNORM : DXGI_FORMAT_B8G8R8A8_UNORM;
    const DXGI_COLOR_SPACE_TYPE space = enable
        ? DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020
        : DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709;
    HRESULT hr = swapChain_->ResizeBuffers(0, desc.Width, desc.Height, format, desc.Flags);
    if (SUCCEEDED(hr)) hr = sc3->SetColorSpace1(space);
    if (FAILED(hr) && enable) {
        hdrRetry_ = false;
        hdrOutput_ = false;
        hasHdrMeta_ = false;
        char note[112];
        std::snprintf(note, sizeof(note), "RENDER HDR10 swapchain switch failed hr=0x%08lx; staying SDR",
            static_cast<unsigned long>(hr));
        xjar::logNote(note);
        check_hresult(swapChain_->ResizeBuffers(0, desc.Width, desc.Height, DXGI_FORMAT_B8G8R8A8_UNORM, desc.Flags));
        (void)sc3->SetColorSpace1(DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709);
        bindTargets();
        return;
    }
    check_hresult(hr);
    hdrOutput_ = enable;
    hasHdrMeta_ = false;
    if (!enable) {
        if (auto sc4 = swapChain_.try_as<IDXGISwapChain4>()) {
            (void)sc4->SetHDRMetaData(DXGI_HDR_METADATA_TYPE_NONE, 0, nullptr);
        }
    }
    bindTargets();
    xjar::logNote(enable
        ? "RENDER switched swapchain to HDR10 PQ (R10G10B10A2 BT.2020)"
        : "RENDER switched swapchain to SDR (BGRA8 BT.709)");
}

void Renderer::applyHdrMetadata(const AVFrame* frame) {
    if (!hdrOutput_) return;
    auto sc4 = swapChain_.try_as<IDXGISwapChain4>();
    if (!sc4) return;
    const auto meta = hdrMetadataFor(frame);
    if (hasHdrMeta_ && std::memcmp(&meta, &lastHdrMeta_, sizeof(meta)) == 0) return;
    if (SUCCEEDED(sc4->SetHDRMetaData(
            DXGI_HDR_METADATA_TYPE_HDR10, sizeof(meta), const_cast<DXGI_HDR_METADATA_HDR10*>(&meta)))) {
        lastHdrMeta_ = meta;
        hasHdrMeta_ = true;
    }
}

void Renderer::bindTargets() {
    com_ptr<ID3D11Texture2D> back;
    check_hresult(swapChain_->GetBuffer(0, __uuidof(ID3D11Texture2D), back.put_void()));
    check_hresult(device_->CreateRenderTargetView(back.get(), nullptr, target_.put()));
}

Renderer::DrawResult Renderer::draw(const XjarFrame& frame, VideoDecoder& decoder) {
    if (frameWaitable_) WaitForSingleObjectEx(frameWaitable_, 100, TRUE);

    if (frame.streaming) {
        if (!wasStreaming_) {
            wasStreaming_ = true;
            hdrRetry_ = true;
        }
    } else {
        wasStreaming_ = false;
        tearingLogged_ = false;
        tearingFailedLogged_ = false;
        if (hdrOutput_) setHdrOutput(false);
        releaseUpscaleTargets();
    }

    if (!target_) bindTargets();
    egui_->applyTextures(frame);

    xjar::phase = "render";
    DrawResult result{};
    bool fullViewport = false;

    if (frame.streaming) {
        result = drawVideo(frame, decoder, fullViewport);
        if (!fullViewport) {
            auto* rtv = target_.get();
            context_->OMSetRenderTargets(1, &rtv, nullptr);
            const float black[4] = {0, 0, 0, 1};
            context_->ClearRenderTargetView(rtv, black);
            context_->OMSetRenderTargets(0, nullptr, nullptr);
        }
    } else {
        if (current_) {
            clearSrvCache();
            av_frame_free(&current_);
        }
        auto* rtv = target_.get();
        context_->OMSetRenderTargets(1, &rtv, nullptr);
        context_->ClearRenderTargetView(rtv, frame.clear_rgba);
        context_->OMSetRenderTargets(0, nullptr, nullptr);
    }

    // Draw egui launcher or in-stream HUD / Quick Menu directly into SDR or HDR10 PQ swapchain.
    if (frame.mesh_count > 0) {
        xjar::phase = "draw UI";
        egui_->draw(frame, target_.get(), width_, height_, hdrOutput_);
    }

    const bool useTearing = frame.streaming && tearingSupported_ && frame.vrr_requested;
    xjar::phase = "present";
    HRESULT presented = useTearing
        ? swapChain_->Present(0, DXGI_PRESENT_ALLOW_TEARING)
        : swapChain_->Present(1, 0);
    if (useTearing && SUCCEEDED(presented)) {
        result.tearingActive = true;
        if (!tearingLogged_) {
            tearingLogged_ = true;
            xjar::logNote("RENDER VRR tearing present active");
        }
    } else if (FAILED(presented) && useTearing) {
        if (!tearingFailedLogged_) {
            tearingFailedLogged_ = true;
            char note[112];
            std::snprintf(note, sizeof(note),
                "RENDER VRR tearing present failed hr=0x%08lx; falling back to VSync",
                static_cast<unsigned long>(presented));
            xjar::logNote(note);
        }
        presented = swapChain_->Present(1, 0);
    }
    check_hresult(presented);
    return result;
}

Renderer::DrawResult Renderer::drawVideo(const XjarFrame& frame, VideoDecoder& decoder, bool& fullViewport) {
    auto next = decoder.take();
    DrawResult result{next.frame != nullptr, false, next.decodedAtUs};
    if (next.frame) {
        if (current_) av_frame_free(&current_);
        current_ = next.frame;
    }
    if (!current_ || !current_->data[0] || current_->width <= 0 || current_->height <= 0) {
        fullViewport = false;
        return result;
    }

    auto* texture = reinterpret_cast<ID3D11Texture2D*>(current_->data[0]);
    const UINT slice = static_cast<UINT>(reinterpret_cast<std::uintptr_t>(current_->data[1]));
    D3D11_TEXTURE2D_DESC surface{};
    texture->GetDesc(&surface);
    if (!surface.Width || !surface.Height) {
        fullViewport = false;
        return result;
    }

    result.hdr = isHdr10Frame(*current_, surface);
    if (result.hdr != hdrOutput_) setHdrOutput(result.hdr);
    if (result.hdr) applyHdrMetadata(current_);
    if (!target_) bindTargets();

    if (texture != srvTexture_) {
        clearSrvCache();
        srvTexture_ = texture;
    }
    if (slice >= srvCache_.size()) srvCache_.resize(static_cast<std::size_t>(slice) + 1);
    auto& entry = srvCache_[slice];
    if (!entry.first || !entry.second) {
        const bool ten = surface.Format == DXGI_FORMAT_P010;
        D3D11_SHADER_RESOURCE_VIEW_DESC view{};
        view.ViewDimension = D3D11_SRV_DIMENSION_TEXTURE2DARRAY;
        view.Texture2DArray.MipLevels = 1;
        view.Texture2DArray.ArraySize = 1;
        view.Texture2DArray.FirstArraySlice = slice;
        view.Format = ten ? DXGI_FORMAT_R16_UNORM : DXGI_FORMAT_R8_UNORM;
        HRESULT hr = device_->CreateShaderResourceView(texture, &view, entry.first.put());
        view.Format = ten ? DXGI_FORMAT_R16G16_UNORM : DXGI_FORMAT_R8G8_UNORM;
        if (SUCCEEDED(hr)) hr = device_->CreateShaderResourceView(texture, &view, entry.second.put());
        if (FAILED(hr)) {
            entry.first = nullptr;
            entry.second = nullptr;
            if (!viewFailed_) {
                viewFailed_ = true;
                char note[112];
                std::snprintf(note, sizeof(note), "RENDER cannot sample decoder surface hr=0x%08lx format=%d",
                    static_cast<unsigned long>(hr), static_cast<int>(surface.Format));
                xjar::logNote(note);
            }
            fullViewport = false;
            return {};
        }
    }

    const float scale = std::min(width_ / static_cast<float>(current_->width),
                                 height_ / static_cast<float>(current_->height));
    const float outW = std::floor(current_->width * scale + 0.5f);
    const float outH = std::floor(current_->height * scale + 0.5f);
    const float outX = std::floor((width_ - outW) * 0.5f);
    const float outY = std::floor((height_ - outH) * 0.5f);

    fullViewport = (outW >= width_ - 1.0f && outH >= height_ - 1.0f);
    if (!fullViewport) {
        auto* rtv = target_.get();
        context_->OMSetRenderTargets(1, &rtv, nullptr);
        const float black[4] = {0, 0, 0, 1};
        context_->ClearRenderTargetView(rtv, black);
        fullViewport = true;
    }

    const DirectConstants dc = buildDirectConstants(*current_, surface, result.hdr, hdrOutput_);
    context_->UpdateSubresource(directCb_.get(), 0, nullptr, &dc, 0, 0);

    const bool wantUpscale =
        (frame.upscaler == XJAR_UPSCALE_FSR1 || frame.upscaler == XJAR_UPSCALE_SGSR1) &&
        (static_cast<unsigned>(outW) > static_cast<unsigned>(current_->width) ||
         static_cast<unsigned>(outH) > static_cast<unsigned>(current_->height));

    ID3D11ShaderResourceView* yuvSrvs[2] = {entry.first.get(), entry.second.get()};
    ID3D11Buffer* dcBuf = directCb_.get();
    ID3D11SamplerState* smp = sampler_.get();

    context_->RSSetState(nullptr);
    context_->OMSetBlendState(nullptr, nullptr, 0xffffffff);
    context_->OMSetDepthStencilState(nullptr, 0);
    context_->IASetInputLayout(nullptr);
    context_->IASetPrimitiveTopology(D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
    context_->GSSetShader(nullptr, nullptr, 0);
    context_->HSSetShader(nullptr, nullptr, 0);
    context_->DSSetShader(nullptr, nullptr, 0);

    if (!wantUpscale) {
        auto* rtv = target_.get();
        const D3D11_VIEWPORT vp{outX, outY, outW, outH, 0.0f, 1.0f};
        context_->OMSetRenderTargets(1, &rtv, nullptr);
        context_->RSSetViewports(1, &vp);
        context_->VSSetShader(directVs_.get(), nullptr, 0);
        context_->VSSetConstantBuffers(0, 1, &dcBuf);
        context_->PSSetShader(directPs_.get(), nullptr, 0);
        context_->PSSetConstantBuffers(0, 1, &dcBuf);
        context_->PSSetShaderResources(0, 2, yuvSrvs);
        context_->PSSetSamplers(0, 1, &smp);
        context_->Draw(3, 0);
        ID3D11ShaderResourceView* none[2]{};
        context_->PSSetShaderResources(0, 2, none);
        context_->OMSetRenderTargets(0, nullptr, nullptr);
        return result;
    }

    // Pass 1: YUV -> RGB into native-video-size staging texture.
    const DXGI_FORMAT stageFmt = hdrOutput_ ? DXGI_FORMAT_R10G10B10A2_UNORM : DXGI_FORMAT_B8G8R8A8_UNORM;
    const unsigned inW = static_cast<unsigned>(current_->width);
    const unsigned inH = static_cast<unsigned>(current_->height);
    const unsigned dstW = static_cast<unsigned>(outW);
    const unsigned dstH = static_cast<unsigned>(outH);

    ensureUpscaleTarget(stageTex_, stageRtv_, stageSrv_, inW, inH, stageFmt);
    auto* stageRtv = stageRtv_.get();
    const D3D11_VIEWPORT stageVp{0.0f, 0.0f, static_cast<float>(inW), static_cast<float>(inH), 0.0f, 1.0f};
    context_->OMSetRenderTargets(1, &stageRtv, nullptr);
    context_->RSSetViewports(1, &stageVp);
    context_->VSSetShader(directVs_.get(), nullptr, 0);
    context_->VSSetConstantBuffers(0, 1, &dcBuf);
    context_->PSSetShader(directPs_.get(), nullptr, 0);
    context_->PSSetConstantBuffers(0, 1, &dcBuf);
    context_->PSSetShaderResources(0, 2, yuvSrvs);
    context_->PSSetSamplers(0, 1, &smp);
    context_->Draw(3, 0);

    ID3D11ShaderResourceView* none[2]{};
    context_->PSSetShaderResources(0, 2, none);

    // Pass 2 (+ optional Pass 3 RCAS for FSR1): Nightjar upscale.hlsl.
    const float sharp = std::clamp(frame.upscale_sharpness, 0.0f, 1.0f);
    ID3D11Buffer* ucBuf = upscaleCb_.get();
    context_->VSSetShader(upscaleVs_.get(), nullptr, 0);
    context_->PSSetShader(upscalePs_.get(), nullptr, 0);
    context_->PSSetConstantBuffers(0, 1, &ucBuf);
    context_->PSSetSamplers(0, 1, &smp);

    if (frame.upscaler == XJAR_UPSCALE_FSR1 && sharp > 0.01f) {
        // EASU -> easuTex_, then RCAS -> swapchain backbuffer.
        ensureUpscaleTarget(easuTex_, easuRtv_, easuSrv_, dstW, dstH, stageFmt);
        UpscaleConstants uc{{static_cast<float>(inW), static_cast<float>(inH)},
                            {static_cast<float>(dstW), static_cast<float>(dstH)},
                            2.0f, sharp, 1u, 0.0f};
        context_->UpdateSubresource(upscaleCb_.get(), 0, nullptr, &uc, 0, 0);
        auto* easuRtv = easuRtv_.get();
        auto* srcSrv = stageSrv_.get();
        const D3D11_VIEWPORT easuVp{0.0f, 0.0f, static_cast<float>(dstW), static_cast<float>(dstH), 0.0f, 1.0f};
        context_->OMSetRenderTargets(1, &easuRtv, nullptr);
        context_->RSSetViewports(1, &easuVp);
        context_->PSSetShaderResources(0, 1, &srcSrv);
        context_->Draw(3, 0);
        context_->PSSetShaderResources(0, 1, none);

        UpscaleConstants rcas{{static_cast<float>(dstW), static_cast<float>(dstH)},
                              {static_cast<float>(dstW), static_cast<float>(dstH)},
                              2.0f, sharp, 2u, 0.0f};
        context_->UpdateSubresource(upscaleCb_.get(), 0, nullptr, &rcas, 0, 0);
        auto* backRtv = target_.get();
        auto* easuSrv = easuSrv_.get();
        const D3D11_VIEWPORT backVp{outX, outY, outW, outH, 0.0f, 1.0f};
        context_->OMSetRenderTargets(1, &backRtv, nullptr);
        context_->RSSetViewports(1, &backVp);
        context_->PSSetShaderResources(0, 1, &easuSrv);
        context_->Draw(3, 0);
        context_->PSSetShaderResources(0, 1, none);
    } else {
        // Single-pass SGSR1 (mode=0) or FSR1 EASU without sharpening (mode=1).
        UpscaleConstants uc{{static_cast<float>(inW), static_cast<float>(inH)},
                            {static_cast<float>(dstW), static_cast<float>(dstH)},
                            1.0f + sharp * 2.0f, sharp,
                            frame.upscaler == XJAR_UPSCALE_FSR1 ? 1u : 0u, 0.0f};
        context_->UpdateSubresource(upscaleCb_.get(), 0, nullptr, &uc, 0, 0);
        auto* backRtv = target_.get();
        auto* srcSrv = stageSrv_.get();
        const D3D11_VIEWPORT backVp{outX, outY, outW, outH, 0.0f, 1.0f};
        context_->OMSetRenderTargets(1, &backRtv, nullptr);
        context_->RSSetViewports(1, &backVp);
        context_->PSSetShaderResources(0, 1, &srcSrv);
        context_->Draw(3, 0);
        context_->PSSetShaderResources(0, 1, none);
    }

    context_->OMSetRenderTargets(0, nullptr, nullptr);
    return result;
}

void Renderer::trim() noexcept {
    releaseUpscaleTargets();
    if (egui_) egui_->clearTextures();
    if (auto d = device_.try_as<IDXGIDevice3>()) d->Trim();
}
