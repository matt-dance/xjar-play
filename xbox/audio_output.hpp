// SPDX-License-Identifier: GPL-3.0-only
#pragma once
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

// Persistent UI-thread XAudio2 engine + low-latency pull-model Opus multistream playout queue
// (Stereo / 5.1 / 7.1, 48 kHz s16, three 240-frame blocks = 15 ms hardware pipeline).
class AudioOutput final : private IXAudio2VoiceCallback {
public:
    ~AudioOutput() { shutdown(); }

    // Create and hold the XAudio2 engine + default 48 kHz stereo mastering voice on the main UI thread.
    void initEngine();
    void suspend() noexcept;
    void resume() noexcept;
    void shutdown() noexcept;

    // Per-stream Opus decoder + source voice lifecycle (may be called from nightjar-core worker threads).
    bool init(const XjarAudioConfig& config);
    // Called from nightjar-core's audio thread. opusData == nullptr triggers Opus PLC.
    void playPacket(const std::uint8_t* opusData, std::size_t len);
    void stop();

private:
    static constexpr unsigned kBlocks = 3;
    static constexpr unsigned kBlockFrames = 240;       // exact 5.0 ms @ 48 kHz matching Opus packet cadence (~15 ms queue)
    static constexpr unsigned kCapacityFrames = 9600;   // 200 ms @ 48 kHz ring capacity
    static constexpr unsigned kMaxChannels = 8;
    static constexpr unsigned kMaxDecodeFrames = 5760;  // up to 120 ms Opus frame @ 48 kHz
    static constexpr unsigned kBaseTargetFrames = 480;  // 10 ms initial jitter target
    static constexpr unsigned kMaxTargetFrames = 1920;  // 40 ms max adaptive jitter target
    static constexpr unsigned kRecoverFrames = 48000 * 15;

    void submitBlock(unsigned index) noexcept;
    void ensureEngineLocked() noexcept;
    bool ensureMasteringVoiceLocked(std::uint32_t sampleRate, std::uint32_t desiredCh, std::uint32_t& outCh) noexcept;
    void pushPcmLocked(const std::int16_t* pcm, unsigned frames) noexcept;
    void popBlockLocked(std::int16_t* out) noexcept;
    void resetQueueLocked() noexcept;

    void STDMETHODCALLTYPE OnBufferEnd(void* context) noexcept override;
    void STDMETHODCALLTYPE OnVoiceProcessingPassStart(UINT32) noexcept override {}
    void STDMETHODCALLTYPE OnVoiceProcessingPassEnd() noexcept override {}
    void STDMETHODCALLTYPE OnStreamEnd() noexcept override {}
    void STDMETHODCALLTYPE OnBufferStart(void*) noexcept override {}
    void STDMETHODCALLTYPE OnLoopEnd(void*) noexcept override {}
    void STDMETHODCALLTYPE OnVoiceError(void*, HRESULT hr) noexcept override;

    // Never hold decodeLock_ inside OnBufferEnd(), and never hold queueLock_ across DestroyVoice().
    std::mutex decodeLock_;
    std::mutex queueLock_;

    OpusMSDecoder* opus_ = nullptr;
    winrt::com_ptr<IXAudio2> engine_;
    IXAudio2MasteringVoice* master_ = nullptr;
    IXAudio2SourceVoice* voice_ = nullptr;
    std::uint32_t masterSampleRate_ = 0;
    std::uint32_t masterChannels_ = 0;

    std::uint32_t sampleRate_ = 48000;
    std::uint32_t inputChannels_ = 2;
    std::uint32_t outputChannels_ = 2;
    std::uint32_t samplesPerFrame_ = 240;

    std::atomic_bool running_{false};
    std::atomic_bool firstPacketLogged_{false};
    std::atomic_bool firstAudibleLogged_{false};
    std::atomic<std::uint64_t> packetsDecoded_{0};
    std::atomic<std::uint64_t> audiblePackets_{0};
    std::atomic<std::uint64_t> callbacksEnded_{0};
    std::atomic_uint maxPeakAbs_{0};
    std::atomic_uint decodeErrors_{0};
    std::atomic_uint voiceErrors_{0};
    std::uint64_t lastHealthLogUs_ = 0; // guarded by decodeLock_

    // Circular PCM ring buffer protected by queueLock_.
    std::vector<std::int16_t> ring_;
    std::vector<std::int16_t> decodeBuf_;
    unsigned read_ = 0;
    unsigned used_ = 0;
    unsigned targetFrames_ = kBaseTargetFrames;
    unsigned packetFrames_ = 240;
    unsigned cleanFrames_ = 0;
    unsigned droppedFrames_ = 0;
    unsigned underruns_ = 0;
    unsigned primedCount_ = 0;
    bool primed_ = false;

    std::array<std::array<std::int16_t, kBlockFrames * kMaxChannels>, kBlocks> blocks_{};
};
