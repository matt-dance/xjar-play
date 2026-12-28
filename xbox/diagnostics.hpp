// SPDX-License-Identifier: GPL-3.0-only
#pragma once
#include <cstdio>
#include <string>

namespace xjar {
inline thread_local const char* phase = "idle";

void setPaths(const std::string& localDir, const std::string& installedDir);
const char* localFolder() noexcept;
std::string appFile(const char* relative);
void openLog(const char* filename);
void logNote(const char* line) noexcept;
void fatalNote(const char* line) noexcept;
std::uint64_t clockUs() noexcept;
void raiseThreadPriority(int level) noexcept;
} // namespace xjar
