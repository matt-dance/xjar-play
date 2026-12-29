// SPDX-License-Identifier: GPL-3.0-only
// Frame pool setup follows moonlight-xbox / xnow-play (GPL-3.0).
#include "video_decoder.hpp"
#include "diagnostics.hpp"
#include "xjar_core.h"
#include <atomic>
#include <cstdarg>
#include <cstdio>
#include <utility>

extern "C" {
#include <libavcodec/avcodec.h>
#include <libavutil/hwcontext.h>
#include <libavutil/hwcontext_d3d11va.h>
#include <libavutil/log.h>
}

namespace {
// D3D11_DECODER_PROFILE_AV1_VLD_PROFILE0: {b8be4ccb-cf53-46ba-8d59-d6b8a6da5d2a}
constexpr GUID kAv1Profile0 = {
    0xb8be4ccb, 0xcf53, 0x46ba, {0x8d, 0x59, 0xd6, 0xb8, 0xa6, 0xda, 0x5d, 0x2a}
};

void ffmpegLog(void*, int level, const char* format, va_list args) {
    if (level > AV_LOG_ERROR) return;
    static std::atomic_uint lines{0};
    if (++lines > 200) return;
    char text[256], note[288];
    std::vsnprintf(text, sizeof(text), format, args);
    for (char* c = text; *c; ++c) {
        if (*c == '\n' || *c == '\r') *c = ' ';
    }
    std::snprintf(note, sizeof(note), "FFMPEG %s", text);
    xjar::logNote(note);
}

void logError(const char* what, int error) {
    char text[160];
    std::snprintf(text, sizeof(text), "DECODER %s error=%d", what, error);
    xjar::logNote(text);
}

// Decoder surfaces must carry D3D11_BIND_SHADER_RESOURCE so the renderer samples them zero-copy.
AVPixelFormat chooseFormat(AVCodecContext* codec, const AVPixelFormat* offered) {
    for (; *offered != AV_PIX_FMT_NONE; ++offered) {
        if (*offered != AV_PIX_FMT_D3D11) continue;
        AVBufferRef* pool = nullptr;
        int error = avcodec_get_hw_frames_parameters(codec, codec->hw_device_ctx, AV_PIX_FMT_D3D11, &pool);
        if (error >= 0) {
            auto* frames = reinterpret_cast<AVHWFramesContext*>(pool->data);
            frames->initial_pool_size += 4; // one waiting, one on screen, and slack for the GPU
            reinterpret_cast<AVD3D11VAFramesContext*>(frames->hwctx)->BindFlags |= D3D11_BIND_SHADER_RESOURCE;
            error = av_hwframe_ctx_init(pool);
        }
        if (error < 0) {
            logError("surface pool", error);
            av_buffer_unref(&pool);
            break;
        }
        av_buffer_unref(&codec->hw_frames_ctx);
        codec->hw_frames_ctx = pool;
        return AV_PIX_FMT_D3D11;
    }
    logError("no hardware format offered", 0);
    return AV_PIX_FMT_NONE;
}
} // namespace

VideoDecoder::VideoDecoder(winrt::com_ptr<ID3D11Device> device)
    : device_(std::move(device)),
      readyEvent_(CreateEventExW(nullptr, nullptr, 0, EVENT_MODIFY_STATE | SYNCHRONIZE)) {}

VideoDecoder::~VideoDecoder() {
    close();
    if (readyEvent_) {
        CloseHandle(readyEvent_);
        readyEvent_ = nullptr;
    }
}

bool VideoDecoder::probeAv1(ID3D11Device* device) noexcept {
    if (!device) return false;
    if (!avcodec_find_decoder(AV_CODEC_ID_AV1)) return false;
    winrt::com_ptr<ID3D11VideoDevice> video;
    if (FAILED(device->QueryInterface(__uuidof(ID3D11VideoDevice), video.put_void())) || !video) {
        return false;
    }
    const UINT count = video->GetVideoDecoderProfileCount();
    for (UINT i = 0; i < count; ++i) {
        GUID profile{};
        if (SUCCEEDED(video->GetVideoDecoderProfile(i, &profile)) && profile == kAv1Profile0) {
            return true;
        }
    }
    return false;
}

bool VideoDecoder::open(std::uint32_t codec, std::uint32_t width, std::uint32_t height,
                        std::uint32_t fps, bool hdr10) {
    close();
    av_log_set_callback(ffmpegLog);

    AVCodecID id = AV_CODEC_ID_H264;
    const char* name = "H264";
    if (codec == XJAR_CODEC_HEVC) {
        id = AV_CODEC_ID_HEVC;
        name = "HEVC";
    } else if (codec == XJAR_CODEC_AV1) {
        id = AV_CODEC_ID_AV1;
        name = "AV1";
    }

    const AVCodec* decoder = avcodec_find_decoder(id);
    codec_ = decoder ? avcodec_alloc_context3(decoder) : nullptr;
    packet_ = av_packet_alloc();
    scratch_ = av_frame_alloc();
    AVBufferRef* hardware = av_hwdevice_ctx_alloc(AV_HWDEVICE_TYPE_D3D11VA);
    if (!codec_ || !packet_ || !scratch_ || !hardware) {
        logError("not available", 0);
        av_buffer_unref(&hardware);
        close();
        return false;
    }

    auto* d3d = static_cast<AVD3D11VADeviceContext*>(
        reinterpret_cast<AVHWDeviceContext*>(hardware->data)->hwctx);
    d3d->device = device_.get();
    d3d->device->AddRef(); // FFmpeg releases this reference
    int error = av_hwdevice_ctx_init(hardware);
    if (error < 0) {
        logError("D3D11 video device", error);
        av_buffer_unref(&hardware);
        close();
        return false;
    }

    codec_->hw_device_ctx = hardware;
    codec_->get_format = chooseFormat;
    codec_->width = static_cast<int>(width);
    codec_->height = static_cast<int>(height);
    codec_->flags |= AV_CODEC_FLAG_LOW_DELAY;
    codec_->thread_count = 1;

    error = avcodec_open2(codec_, decoder, nullptr);
    if (error < 0) {
        logError("open", error);
        close();
        return false;
    }

    char note[128];
    std::snprintf(note, sizeof(note), "DECODER opened %s %ux%u@%u%s",
        name, width, height, fps, hdr10 ? " HDR10" : "");
    xjar::logNote(note);
    return true;
}

bool VideoDecoder::submit(const std::uint8_t* data, std::size_t size, bool isIdr, std::uint64_t ptsUs) {
    if (!codec_ || !packet_ || !scratch_ || !data || !size) return false;
    if (needFlush_ && isIdr) {
        avcodec_flush_buffers(codec_);
        needFlush_ = false;
    }
    packet_->data = const_cast<std::uint8_t*>(data);
    packet_->size = static_cast<int>(size);
    packet_->pts = static_cast<std::int64_t>(ptsUs);
    int error = avcodec_send_packet(codec_, packet_);
    packet_->data = nullptr;
    packet_->size = 0;
    if (error < 0) {
        needFlush_ = true;
        const unsigned count = decodeErrors_.fetch_add(1, std::memory_order_relaxed) + 1;
        if (count <= 5 || count % 200 == 0) {
            char note[128];
            std::snprintf(note, sizeof(note), "DECODER send_packet error=%d idr=%d size=%zu count=%u",
                error, isIdr ? 1 : 0, size, count);
            xjar::logNote(note);
        }
        return false;
    }

    for (;;) {
        error = avcodec_receive_frame(codec_, scratch_);
        if (error == AVERROR(EAGAIN) || error == AVERROR_EOF) return true;
        if (error < 0 || scratch_->format != AV_PIX_FMT_D3D11 ||
            scratch_->decode_error_flags || (scratch_->flags & AV_FRAME_FLAG_CORRUPT)) {
            needFlush_ = true;
            const unsigned count = decodeErrors_.fetch_add(1, std::memory_order_relaxed) + 1;
            if (count <= 5 || count % 200 == 0) {
                char note[160];
                std::snprintf(note, sizeof(note),
                    "DECODER receive_frame error=%d fmt=%d errflags=%d flags=%d count=%u",
                    error, static_cast<int>(scratch_->format),
                    scratch_->decode_error_flags, scratch_->flags, count);
                xjar::logNote(note);
            }
            av_frame_unref(scratch_);
            return false;
        }
        AVFrame* frame = av_frame_alloc();
        if (!frame) {
            av_frame_unref(scratch_);
            return false;
        }
        av_frame_move_ref(frame, scratch_);
        publish(frame);
    }
}

void VideoDecoder::flush() {
    if (codec_) avcodec_flush_buffers(codec_);
    needFlush_ = false;
}

void VideoDecoder::publish(AVFrame* frame) noexcept {
    const bool hasFrame = frame != nullptr;
    const auto now = hasFrame ? xjar::clockUs() : 0;
    {
        std::lock_guard g(lock_);
        std::swap(latest_, frame);
        latestAtUs_ = now;
        hasFrame_.store(hasFrame, std::memory_order_release);
    }
    if (hasFrame && readyEvent_) SetEvent(readyEvent_);
    av_frame_free(&frame); // drop superseded picture
}

VideoDecoder::ReadyFrame VideoDecoder::take() noexcept {
    std::lock_guard g(lock_);
    hasFrame_.store(false, std::memory_order_release);
    return {std::exchange(latest_, nullptr), std::exchange(latestAtUs_, 0)};
}

bool VideoDecoder::waitForFrame(unsigned timeoutMs) const noexcept {
    if (!readyEvent_) return false;
    return WaitForSingleObjectEx(readyEvent_, timeoutMs, FALSE) == WAIT_OBJECT_0;
}

void VideoDecoder::close() {
    publish(nullptr);
    av_frame_free(&scratch_);
    avcodec_free_context(&codec_);
    av_packet_free(&packet_);
    needFlush_ = false;
    decodeErrors_.store(0, std::memory_order_relaxed);
}
