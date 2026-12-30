// SPDX-License-Identifier: GPL-3.0-only
// Host test: c++ -std=c++20 -Wall -Wextra -Werror -Ixbox tests/audio_playout_test.cpp -o /tmp/t && /tmp/t
#include "audio_playout.hpp"
#include <cstdio>
#include <cstdlib>

using xjar::audio::OutputWatchdog;
using xjar::audio::PlayoutQueue;

#define CHECK(x) \
    do { \
        if (!(x)) { \
            std::printf("%s:%d: failed: %s\n", __FILE__, __LINE__, #x); \
            std::exit(1); \
        } \
    } while (0)

namespace {
constexpr unsigned kBlock = PlayoutQueue::kBlockFrames;
using Block = std::array<std::int16_t, kBlock * 2>;

Block constant(std::int16_t v) {
    Block b;
    b.fill(v);
    return b;
}

int largestStep(const Block& b, int before) {
    int worst = 0;
    for (unsigned i = 0; i < kBlock; ++i) {
        worst = std::max(worst, std::abs(b[i * 2] - before));
        before = b[i * 2];
    }
    return worst;
}

void playsWhatWasPushedOncePrimed() {
    PlayoutQueue q;
    q.open(2, 2, kBlock);
    Block out;
    const auto in = constant(8000);
    q.push(in.data(), kBlock);
    q.push(in.data(), kBlock);
    q.pop(out.data());
    CHECK(!q.primed() && out[0] == 0 && out[kBlock * 2 - 1] == 0);
    q.push(in.data(), kBlock);
    q.pop(out.data());
    CHECK(q.primed() && out[kBlock * 2 - 1] == 8000);
    CHECK(largestStep(out, 0) <= 8000 / 64 + 1);
    q.pop(out.data());
    CHECK(out == in);
}

void gapsAndSkipsHaveNoClickAndRaiseTheTarget() {
    PlayoutQueue q;
    q.open(2, 2, kBlock);
    Block out;
    const auto in = constant(16000);
    for (int i = 0; i < 3; ++i) q.push(in.data(), kBlock);
    for (int i = 0; i < 3; ++i) q.pop(out.data());
    CHECK(out[kBlock * 2 - 1] == 16000);
    q.pop(out.data()); // empty: decays from the last sample instead of jumping to zero
    CHECK(q.underruns() == 1 && q.target() == 960 && out[kBlock * 2 - 1] == 0);
    CHECK(largestStep(out, 16000) <= 16000 / 64 + 1);

    q.open(2, 2, kBlock);
    for (int i = 0; i < 3; ++i) q.push(in.data(), kBlock);
    q.pop(out.data());
    const auto other = constant(-16000);
    for (int i = 0; i < 8; ++i) q.push(other.data(), kBlock);
    CHECK(q.dropped() > 0 && q.used() <= q.target() * 2);
    q.pop(out.data());
    CHECK(out[kBlock * 2 - 1] == -16000);
    CHECK(largestStep(out, 16000) <= 32000 / 64 + 1);
}

void steadyPairsNeverUnderrun() {
    // Windows hosts send 5 ms packets in pairs every 10 ms.
    PlayoutQueue q;
    q.open(2, 2, kBlock);
    Block out;
    const auto in = constant(1000);
    for (int i = 0; i < 2000; ++i) {
        q.push(in.data(), kBlock);
        q.push(in.data(), kBlock);
        q.pop(out.data());
        q.pop(out.data());
    }
    CHECK(q.underruns() == 0 && q.dropped() == 0 && q.primes() == 1);
}

void surroundFoldsDownWithoutLosingDialogue() {
    const std::int16_t centre[6] = {0, 0, 20000, 0, 0, 0};
    std::int16_t out[2] = {};
    xjar::audio::writeOutputFrame(centre, 6, out, 2);
    CHECK(out[0] > 4000 && out[0] == out[1]);
    const std::int16_t full[8] = {32767, 32767, 32767, 32767, 32767, 32767, 32767, 32767};
    xjar::audio::writeOutputFrame(full, 8, out, 2);
    CHECK(out[0] > 32000 && out[1] > 32000);
}

void watchdogReopensALostOrStalledDevice() {
    OutputWatchdog w;
    w.reset(0, 0);
    std::uint64_t now = 0, callbacks = 0;
    for (; now < 5'000'000; now += 5'000) CHECK(!w.shouldReopen(false, ++callbacks, now));
    CHECK(w.healthy());

    // Callbacks stop: reopened once after the stall, then with growing pauses.
    int reopened = 0;
    const auto stalledAt = now;
    for (; now < stalledAt + 20'000'000; now += 5'000) {
        if (w.shouldReopen(false, callbacks, now)) {
            CHECK(now - stalledAt >= OutputWatchdog::kStallUs - 5'000);
            ++reopened;
            w.opened(callbacks, now);
        }
    }
    CHECK(!w.healthy() && reopened >= 3 && reopened <= 8);

    // It comes back, and a later loss is handled at once.
    CHECK(!w.shouldReopen(false, ++callbacks, now) && w.healthy());
    now += 10'000'000;
    CHECK(w.shouldReopen(true, ++callbacks, now));
    CHECK(!w.healthy() && !w.shouldReopen(true, callbacks, now + 5'000));
}
} // namespace

int main() {
    playsWhatWasPushedOncePrimed();
    gapsAndSkipsHaveNoClickAndRaiseTheTarget();
    steadyPairsNeverUnderrun();
    surroundFoldsDownWithoutLosingDialogue();
    watchdogReopensALostOrStalledDevice();
    std::puts("audio playout: ok");
}
