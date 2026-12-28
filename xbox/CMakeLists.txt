# SPDX-License-Identifier: GPL-3.0-only
# FFmpeg's own find module searches for desktop Windows SDK libraries that WindowsApp already provides.
find_path(FFMPEG_INCLUDE libavcodec/avcodec.h REQUIRED)
find_library(AVCODEC avcodec REQUIRED)
find_library(AVUTIL avutil REQUIRED)
find_package(Opus CONFIG REQUIRED)

set(XJAR_CORE_LIB "" CACHE FILEPATH "Path to prebuilt x86_64-uwp-windows-msvc xjar_core.lib")
if(NOT XJAR_CORE_LIB OR NOT EXISTS "${XJAR_CORE_LIB}")
    message(FATAL_ERROR "Pass -DXJAR_CORE_LIB=<path/to/xjar_core.lib> built for x86_64-uwp-windows-msvc")
endif()

set(APPX_VERSION "0.0.1.0" CACHE STRING "Package version; CI raises it so Device Portal upgrades in place")
configure_file(Package.appxmanifest.in ${CMAKE_CURRENT_BINARY_DIR}/Package.appxmanifest @ONLY)

file(GLOB LOGOS CONFIGURE_DEPENDS Assets/*.png)
file(GLOB SOUNDS CONFIGURE_DEPENDS Assets/Sounds/*.wav)

# Bundle license texts for all vendored and vcpkg dependencies inside the MSIX.
set(NOTICES ${CMAKE_CURRENT_BINARY_DIR}/LICENSES.txt)
file(GLOB NOTICE_FILES CONFIGURE_DEPENDS ${CMAKE_SOURCE_DIR}/licenses/*.txt)
file(GLOB DEPENDENCY_NOTICES ${VCPKG_INSTALLED_DIR}/${VCPKG_TARGET_TRIPLET}/share/*/copyright)
if(NOT DEPENDENCY_NOTICES)
    message(FATAL_ERROR "No license texts found for the vcpkg dependencies")
endif()
file(WRITE ${NOTICES} "")
foreach(notice ${CMAKE_SOURCE_DIR}/THIRD_PARTY_NOTICES.md ${CMAKE_SOURCE_DIR}/LICENSE ${NOTICE_FILES} ${DEPENDENCY_NOTICES})
    if(EXISTS "${notice}")
        file(READ ${notice} text)
        get_filename_component(title ${notice} NAME_WE)
        if(title STREQUAL "copyright")
            get_filename_component(title ${notice} DIRECTORY)
            get_filename_component(title ${title} NAME)
        endif()
        file(APPEND ${NOTICES} "==== ${title} ====\n\n${text}\n\n")
    endif()
endforeach()

add_executable(XJAR WIN32
    main.cpp
    diagnostics.cpp
    console.cpp
    renderer.cpp
    egui_painter.cpp
    video_decoder.cpp
    audio_output.cpp
    ui_sounds.cpp
    native_keyboard.cpp
    uwp_rust_std_shims.cpp
    ${CMAKE_CURRENT_BINARY_DIR}/Package.appxmanifest
    ${LOGOS}
    ${SOUNDS}
    ${NOTICES}
)
set_source_files_properties(${LOGOS} PROPERTIES VS_DEPLOYMENT_CONTENT 1 VS_DEPLOYMENT_LOCATION Assets)
set_source_files_properties(${SOUNDS} PROPERTIES VS_DEPLOYMENT_CONTENT 1 VS_DEPLOYMENT_LOCATION "Assets\\Sounds")
set_source_files_properties(${NOTICES} PROPERTIES VS_DEPLOYMENT_CONTENT 1 VS_DEPLOYMENT_LOCATION "")

# Compile HLSL shaders into C headers using SM 5.0 (required by Nightjar's SGSR1 GatherGreen; supported on all Xbox consoles).
if(NOT FXC)
    set(KITS "$ENV{ProgramFiles\(x86\)}")
    file(TO_CMAKE_PATH "${KITS}/Windows Kits/10/bin" KITS)
    file(GLOB FXC_FOUND "${KITS}/${CMAKE_VS_WINDOWS_TARGET_PLATFORM_VERSION}/x64/fxc.exe" "${KITS}/10.*/x64/fxc.exe")
    if(NOT FXC_FOUND)
        message(FATAL_ERROR "fxc.exe not found under ${KITS}; pass -DFXC=<path>")
    endif()
    list(GET FXC_FOUND 0 FXC_PATH)
    set(FXC "${FXC_PATH}" CACHE FILEPATH "Shader compiler")
endif()

set(SHADER_DIR ${CMAKE_CURRENT_SOURCE_DIR}/shaders)

add_custom_command(OUTPUT ${CMAKE_CURRENT_BINARY_DIR}/direct_vs.h
    COMMAND ${FXC} /nologo /O3 /T vs_5_0 /E vertex /Vn g_DirectVS /I ${SHADER_DIR} /Fh ${CMAKE_CURRENT_BINARY_DIR}/direct_vs.h ${SHADER_DIR}/direct.hlsl
    DEPENDS ${SHADER_DIR}/direct.hlsl ${SHADER_DIR}/frame_warp.hlsl VERBATIM)
add_custom_command(OUTPUT ${CMAKE_CURRENT_BINARY_DIR}/direct_ps.h
    COMMAND ${FXC} /nologo /O3 /T ps_5_0 /E draw /Vn g_DirectPS /I ${SHADER_DIR} /Fh ${CMAKE_CURRENT_BINARY_DIR}/direct_ps.h ${SHADER_DIR}/direct.hlsl
    DEPENDS ${SHADER_DIR}/direct.hlsl ${SHADER_DIR}/frame_warp.hlsl VERBATIM)

add_custom_command(OUTPUT ${CMAKE_CURRENT_BINARY_DIR}/upscale_vs.h
    COMMAND ${FXC} /nologo /O3 /T vs_5_0 /E vertex /Vn g_UpscaleVS /Fh ${CMAKE_CURRENT_BINARY_DIR}/upscale_vs.h ${SHADER_DIR}/upscale.hlsl
    DEPENDS ${SHADER_DIR}/upscale.hlsl VERBATIM)
add_custom_command(OUTPUT ${CMAKE_CURRENT_BINARY_DIR}/upscale_ps.h
    COMMAND ${FXC} /nologo /O3 /T ps_5_0 /E fragment /Vn g_UpscalePS /Fh ${CMAKE_CURRENT_BINARY_DIR}/upscale_ps.h ${SHADER_DIR}/upscale.hlsl
    DEPENDS ${SHADER_DIR}/upscale.hlsl VERBATIM)

add_custom_command(OUTPUT ${CMAKE_CURRENT_BINARY_DIR}/egui_vs.h
    COMMAND ${FXC} /nologo /O3 /T vs_5_0 /E EguiVS /Vn g_EguiVS /Fh ${CMAKE_CURRENT_BINARY_DIR}/egui_vs.h ${SHADER_DIR}/egui.hlsl
    DEPENDS ${SHADER_DIR}/egui.hlsl VERBATIM)
add_custom_command(OUTPUT ${CMAKE_CURRENT_BINARY_DIR}/egui_ps.h
    COMMAND ${FXC} /nologo /O3 /T ps_5_0 /E EguiPS /Vn g_EguiPS /Fh ${CMAKE_CURRENT_BINARY_DIR}/egui_ps.h ${SHADER_DIR}/egui.hlsl
    DEPENDS ${SHADER_DIR}/egui.hlsl VERBATIM)

target_sources(XJAR PRIVATE
    ${CMAKE_CURRENT_BINARY_DIR}/direct_vs.h
    ${CMAKE_CURRENT_BINARY_DIR}/direct_ps.h
    ${CMAKE_CURRENT_BINARY_DIR}/upscale_vs.h
    ${CMAKE_CURRENT_BINARY_DIR}/upscale_ps.h
    ${CMAKE_CURRENT_BINARY_DIR}/egui_vs.h
    ${CMAKE_CURRENT_BINARY_DIR}/egui_ps.h
)

if(MSVC)
    target_compile_options(XJAR PRIVATE /W4 /permissive- /Zc:__cplusplus /bigobj /await)
    # Keep Release function addresses for interpreting exception offsets in xjar.log.
    target_link_options(XJAR PRIVATE "/MAP:${CMAKE_CURRENT_BINARY_DIR}/XJAR.map")
endif()

target_include_directories(XJAR PRIVATE
    ${CMAKE_CURRENT_BINARY_DIR}
    ${CMAKE_SOURCE_DIR}/rust/xjar-core/include
    ${FFMPEG_INCLUDE}
)

# No d2d1 / dwrite needed: egui renders directly into the D3D11 SDR or HDR10 PQ swapchain.
target_link_libraries(XJAR PRIVATE
    "${XJAR_CORE_LIB}"
    ${AVCODEC}
    ${AVUTIL}
    Opus::opus
    WindowsApp
    mfuuid
    strmiids
    d3d11
    dxgi
    xaudio2
    bcrypt
    ws2_32
)
