// SPDX-License-Identifier: GPL-3.0-only
#pragma once
#include <atomic>
#include <cstddef>
#include <cstdint>
#include <d3d11_4.h>
#include <mutex>
#include <winrt/base.h>

struct AVCodecContext;
struct AVFrame;
struct AVPacket;

// Zero-copy D3D11VA hardware decoder for H.264, HEVC (8/10-bit), and AV1 on Xbox.
class VideoDecoder {
public:
    struct ReadyFrame {
        AVFrame* frame = nullptr;
        std::uint64_t decodedAtUs = 0;
    };

    explicit VideoDecoder(winrt::com_ptr<ID3D11Device> device);
    ~VideoDecoder();

    // Probe whether this Xbox's D3D11 video device advertises hardware AV1 Main decode.
    static bool probeAv1(ID3D11Device* device) noexcept;

    bool open(std::uint32_t codec, std::uint32_t width, std::uint32_t height, std::uint32_t fps, bool hdr10);
    // Returns true on clean decode, false if the caller should request an IDR keyframe.
    bool submit(const std::uint8_t* data, std::size_t size, bool isIdr, std::uint64_t ptsUs);
    void flush();
    void close();

    // Render thread: takes newest decoded picture (free with av_frame_free).
    ReadyFrame take() noexcept;
    bool hasFrame() const noexcept { return hasFrame_.load(std::memory_order_acquire); }
    bool waitForFrame(unsigned timeoutMs) const noexcept;

private:
    void publish(AVFrame* frame) noexcept;

    winrt::com_ptr<ID3D11Device> device_;
    AVCodecContext* codec_ = nullptr;
    AVPacket* packet_ = nullptr;
    AVFrame* scratch_ = nullptr;
    HANDLE readyEvent_ = nullptr;
    std::mutex lock_;
    AVFrame* latest_ = nullptr;
    std::uint64_t latestAtUs_ = 0;
    std::atomic_bool hasFrame_{false};
    bool needFlush_ = false;
    std::atomic_uint decodeErrors_{0};
};
