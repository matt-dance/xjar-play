# SPDX-License-Identifier: GPL-3.0-only
cmake_minimum_required(VERSION 3.24)
project(XJAR LANGUAGES C CXX)

set(CMAKE_C_STANDARD 11)
set(CMAKE_CXX_STANDARD 20)
set(CMAKE_CXX_STANDARD_REQUIRED ON)
set(CMAKE_CXX_EXTENSIONS OFF)

if(WIN32)
    add_compile_definitions(
        WIN32_LEAN_AND_MEAN
        NOMINMAX
        UNICODE
        _UNICODE
        _WIN32_WINNT=0x0A00
        WINVER=0x0A00
        _CRT_SECURE_NO_WARNINGS
    )
endif()

if(MSVC)
    add_compile_options(/utf-8 /Zc:__cplusplus /EHsc)
endif()

if(CMAKE_SYSTEM_NAME STREQUAL "WindowsStore")
    add_subdirectory(xbox)
else()
    message(STATUS "Non-WindowsStore configure: build Rust core tests with `cargo test -p xjar-core`.")
endif()
