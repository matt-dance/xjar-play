// SPDX-License-Identifier: GPL-3.0-only
#pragma once
#include "audio_playout.hpp"
#include "xjar_core.h"
#include <array>
#include <atomic>
#include <cstddef>
#include <cstdint>
#include <mutex>
#include <vector>
#include <winrt/base.h>
#include <xaudio2.h>

struct OpusMSDecoder;

// Opus multistream decoder feeding a pull-model XAudio2 voice (stereo / 5.1 / 7.1, 48 kHz s16,
// three 5 ms blocks). The engine lives as long as one stream and is built on one thread. Switching
// the HDMI mode at stream start can take the audio device away, so it is reopened when lost.
class AudioOutput final : private IXAudio2VoiceCallback, private IXAudio2EngineCallback {
public:
    struct Status {
        std::uint64_t decoded = 0; // packets decoded in this stream
        std::uint64_t audible = 0; // of those, packets that were not digital silence
        bool playing = false;      // the device is open and taking blocks
    };

    ~AudioOutput() { stop(); }

    // Called from nightjar-core worker threads. False only when the stream cannot be decoded: a
    // device that does not open is retried while the stream runs.
    bool init(const XjarAudioConfig& config);
    // opusData == nullptr triggers Opus PLC.
    void playPacket(const std::uint8_t* opusData, std::size_t len);
    void stop();

    // Any thread: the default audio device changed, reopen on it.
    void deviceChanged() noexcept { deviceLost_.store(true, std::memory_order_release); }
    Status status() const noexcept;

private:
    static constexpr unsigned kBlocks = 3;
    static constexpr unsigned kBlockFrames = xjar::audio::PlayoutQueue::kBlockFrames;
    static constexpr unsigned kMaxChannels = xjar::audio::kMaxChannels;
    static constexpr unsigned kMaxDecodeFrames = 5760; // up to 120 ms Opus frame @ 48 kHz
    static constexpr unsigned kAudiblePeak = 8;        // about -72 dBFS

    bool openOutputLocked() noexcept;
    void closeOutputLocked() noexcept;
    void serviceOutputLocked(std::uint64_t nowUs) noexcept;
    void submitBlock(unsigned index) noexcept;
    void logSummaryLocked(const char* what) noexcept;

    void STDMETHODCALLTYPE OnBufferEnd(void* context) noexcept override;
    void STDMETHODCALLTYPE OnVoiceProcessingPassStart(UINT32) noexcept override {}
    void STDMETHODCALLTYPE OnVoiceProcessingPassEnd() noexcept override {}
    void STDMETHODCALLTYPE OnStreamEnd() noexcept override {}
    void STDMETHODCALLTYPE OnBufferStart(void*) noexcept override {}
    void STDMETHODCALLTYPE OnLoopEnd(void*) noexcept override {}
    void STDMETHODCALLTYPE OnVoiceError(void*, HRESULT hr) noexcept override;
    void STDMETHODCALLTYPE OnProcessingPassStart() noexcept override {}
    void STDMETHODCALLTYPE OnProcessingPassEnd() noexcept override {}
    void STDMETHODCALLTYPE OnCriticalError(HRESULT hr) noexcept override;

    // Never take streamLock_ in an XAudio2 callback, and never hold queueLock_ across DestroyVoice().
    std::mutex streamLock_;
    std::mutex queueLock_;

    OpusMSDecoder* opus_ = nullptr;
    winrt::com_ptr<IXAudio2> engine_;
    IXAudio2MasteringVoice* master_ = nullptr;
    IXAudio2SourceVoice* voice_ = nullptr;

    std::uint32_t sampleRate_ = 48000;
    std::uint32_t inputChannels_ = 2;
    std::uint32_t outputChannels_ = 2;
    std::uint32_t samplesPerFrame_ = 240;

    std::atomic_bool pumping_{false};
    std::atomic_bool deviceLost_{false};
    std::atomic_bool playing_{false};
    std::atomic<std::uint64_t> packetsDecoded_{0};
    std::atomic<std::uint64_t> audiblePackets_{0};
    std::atomic<std::uint64_t> callbacksEnded_{0};
    std::atomic_uint voiceErrors_{0};

    // Guarded by streamLock_.
    xjar::audio::OutputWatchdog watchdog_;
    std::vector<std::int16_t> decodeBuf_;
    std::uint64_t lastHealthLogUs_ = 0;
    unsigned maxPeak_ = 0;
    unsigned decodeErrors_ = 0;
    unsigned reopens_ = 0;

    xjar::audio::PlayoutQueue queue_; // guarded by queueLock_
    std::array<std::array<std::int16_t, kBlockFrames * kMaxChannels>, kBlocks> blocks_{};
};
