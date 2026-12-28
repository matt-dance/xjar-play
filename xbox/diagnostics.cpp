// SPDX-License-Identifier: GPL-3.0-only
#include "diagnostics.hpp"
#include <atomic>
#include <cstdio>
#include <cstring>
#include <mutex>
#include <windows.h>

namespace xjar {
namespace {
std::mutex g_logLock;
std::string g_localDir;
std::string g_installedDir;
FILE* g_logFile = nullptr;
std::atomic<std::uint64_t> g_qpcFreq{0};

std::uint64_t qpcFreq() noexcept {
    auto f = g_qpcFreq.load(std::memory_order_relaxed);
    if (!f) {
        LARGE_INTEGER li{};
        QueryPerformanceFrequency(&li);
        f = li.QuadPart > 0 ? static_cast<std::uint64_t>(li.QuadPart) : 10'000'000ULL;
        g_qpcFreq.store(f, std::memory_order_relaxed);
    }
    return f;
}

void writeLogLocked(const char* prefix, const char* line) noexcept {
    if (!g_logFile || !line) return;
    const auto us = clockUs();
    std::fprintf(g_logFile, "[%llu.%03llu] %s%s\n",
        static_cast<unsigned long long>(us / 1000000ULL),
        static_cast<unsigned long long>((us / 1000ULL) % 1000ULL),
        prefix, line);
    std::fflush(g_logFile);
}
} // namespace

void setPaths(const std::string& localDir, const std::string& installedDir) {
    std::lock_guard guard(g_logLock);
    g_localDir = localDir;
    g_installedDir = installedDir;
}

const char* localFolder() noexcept {
    return g_localDir.c_str();
}

std::string appFile(const char* relative) {
    if (!relative) return {};
    if (g_installedDir.empty()) return std::string(relative);
    std::string out = g_installedDir;
    if (!out.empty() && out.back() != '\\' && out.back() != '/') out.push_back('\\');
    out.append(relative);
    for (char& c : out) {
        if (c == '/') c = '\\';
    }
    return out;
}

void openLog(const char* filename) {
    std::lock_guard guard(g_logLock);
    if (g_logFile) {
        std::fclose(g_logFile);
        g_logFile = nullptr;
    }
    if (g_localDir.empty() || !filename) return;
    std::string path = g_localDir + "\\" + filename;
    std::string prev = g_localDir + "\\" + filename + ".prev";
    MoveFileExA(path.c_str(), prev.c_str(), MOVEFILE_REPLACE_EXISTING);
    g_logFile = std::fopen(path.c_str(), "wb");
}

void logNote(const char* line) noexcept {
    std::lock_guard guard(g_logLock);
    writeLogLocked("", line);
}

void fatalNote(const char* line) noexcept {
    std::lock_guard guard(g_logLock);
    writeLogLocked("FATAL ", line);
}

std::uint64_t clockUs() noexcept {
    LARGE_INTEGER now{};
    QueryPerformanceCounter(&now);
    const auto freq = qpcFreq();
    const auto ticks = static_cast<std::uint64_t>(now.QuadPart);
    const auto secs = ticks / freq;
    const auto rem = ticks % freq;
    return secs * 1000000ULL + (rem * 1000000ULL) / freq;
}

void raiseThreadPriority(int level) noexcept {
    const int prio = level >= 2 ? THREAD_PRIORITY_TIME_CRITICAL
                   : level == 1 ? THREAD_PRIORITY_HIGHEST
                                : THREAD_PRIORITY_ABOVE_NORMAL;
    (void)SetThreadPriority(GetCurrentThread(), prio);
}
} // namespace xjar
