// SPDX-License-Identifier: GPL-3.0-only
// XJAR Play Xbox Series X|S / Xbox One UWP shell.
// Combines xnow-play's proven CoreApplication / 250 Hz WGI / HDR10 / VRR / device-lost shell
// with the Rust xjar-core engine (nightjar-core + XNOW Play-aligned egui TV shell).
#include <unknwn.h> // before C++/WinRT for classic COM interop
#include "audio_output.hpp"
#include "console.hpp"
#include "diagnostics.hpp"
#include "native_keyboard.hpp"
#include "pad_gate.hpp"
#include "renderer.hpp"
#include "ui_sounds.hpp"
#include "video_decoder.hpp"
#include "xjar_core.h"

#include <algorithm>
#include <array>
#include <atomic>
#include <chrono>
#include <cmath>
#include <cstdio>
#include <cstdlib>
#include <exception>
#include <memory>
#include <mutex>
#include <string>
#include <thread>
#include <tuple>
#include <utility>

#include <winrt/Windows.ApplicationModel.Activation.h>
#include <winrt/Windows.ApplicationModel.Core.h>
#include <winrt/Windows.ApplicationModel.ExtendedExecution.h>
#include <winrt/Windows.ApplicationModel.h>
#include <winrt/Windows.Devices.Input.h>
#include <winrt/Windows.Foundation.Collections.h>
#include <winrt/Windows.Foundation.h>
#include <winrt/Windows.Gaming.Input.h>
#include <winrt/Windows.Media.Devices.h>
#include <winrt/Windows.Storage.h>
#include <winrt/Windows.System.h>
#include <winrt/Windows.UI.Core.h>
#include <winrt/Windows.UI.Input.h>
#include <winrt/Windows.UI.ViewManagement.h>

using namespace winrt;
using namespace Windows::ApplicationModel;
using namespace Windows::ApplicationModel::Core;
using namespace Windows::ApplicationModel::ExtendedExecution;
using namespace Windows::Devices::Input;
using namespace Windows::Gaming::Input;
using namespace Windows::System;
using namespace Windows::UI::Core;

namespace {
struct PadSample {
    Gamepad device{nullptr};
    bool connected = false;
    std::uint32_t buttons = 0;
    std::uint8_t lt = 0;
    std::uint8_t rt = 0;
    std::int16_t lx = 0;
    std::int16_t ly = 0;
    std::int16_t rx = 0;
    std::int16_t ry = 0;
};

std::int16_t toAxis(double v, int deadzonePct = 0) noexcept {
    double c = std::clamp(v, -1.0, 1.0);
    if (deadzonePct > 0) {
        const double dz = std::clamp(deadzonePct, 0, 30) / 100.0;
        const double mag = std::abs(c);
        if (mag <= dz) {
            c = 0.0;
        } else {
            const double scaled = (mag - dz) / (1.0 - dz);
            c = c < 0.0 ? -scaled : scaled;
        }
    }
    return static_cast<std::int16_t>(std::lround(c * 32767.0));
}

std::uint8_t toTrigger(double v) noexcept {
    const double c = std::clamp(v, 0.0, 1.0);
    return static_cast<std::uint8_t>(std::lround(c * 255.0));
}

std::string queryClockText() {
    wchar_t time[32]{};
    if (!GetTimeFormatEx(LOCALE_NAME_USER_DEFAULT, TIME_NOSECONDS, nullptr, nullptr, time,
                         static_cast<int>(std::size(time)))) {
        return {};
    }
    const int n = WideCharToMultiByte(CP_UTF8, 0, time, -1, nullptr, 0, nullptr, nullptr);
    if (n <= 1) return {};
    std::string out(static_cast<std::size_t>(n), '\0');
    WideCharToMultiByte(CP_UTF8, 0, time, -1, out.data(), n, nullptr, nullptr);
    out.pop_back();
    return out;
}

PadSample readReading(const Gamepad& device, int deadzonePct = 0) {
    PadSample s{};
    const auto r = device.GetCurrentReading();
    s.device = device;
    s.connected = true;
    using B = GamepadButtons;
    constexpr std::pair<B, std::uint32_t> kMap[] = {
        {B::DPadUp, xjar::pad::kUp},
        {B::DPadDown, xjar::pad::kDown},
        {B::DPadLeft, xjar::pad::kLeft},
        {B::DPadRight, xjar::pad::kRight},
        {B::Menu, xjar::pad::kStart},
        {B::View, xjar::pad::kBack},
        {B::LeftThumbstick, xjar::pad::kLS},
        {B::RightThumbstick, xjar::pad::kRS},
        {B::LeftShoulder, xjar::pad::kLB},
        {B::RightShoulder, xjar::pad::kRB},
        {B::A, xjar::pad::kA},
        {B::B, xjar::pad::kB},
        {B::X, xjar::pad::kX},
        {B::Y, xjar::pad::kY},
    };
    for (const auto& [btn, bit] : kMap) {
        if ((r.Buttons & btn) == btn) s.buttons |= bit;
    }
    s.lt = toTrigger(r.LeftTrigger);
    s.rt = toTrigger(r.RightTrigger);
    s.lx = toAxis(r.LeftThumbstickX, deadzonePct);
    s.ly = toAxis(r.LeftThumbstickY, deadzonePct);
    s.rx = toAxis(r.RightThumbstickX, deadzonePct);
    s.ry = toAxis(r.RightThumbstickY, deadzonePct);
    return s;
}

void vibrate(const Gamepad& device, const GamepadVibration& v) noexcept {
    try {
        if (device) device.Vibration(v);
    } catch (const hresult_error&) {}
}

void noteMemory(const char* when) noexcept {
    try {
        using Windows::System::MemoryManager;
        constexpr double mb = 1024.0 * 1024.0;
        char note[96];
        std::snprintf(note, sizeof(note), "MEMORY %s: %.0f of %.0f MB",
            when, MemoryManager::AppMemoryUsage() / mb, MemoryManager::AppMemoryUsageLimit() / mb);
        xjar::logNote(note);
    } catch (const hresult_error&) {}
}

std::uint8_t currentKeyModifiers(const CoreWindow& win) noexcept {
    std::uint8_t mods = 0;
    try {
        auto down = [&](VirtualKey k) {
            return (win.GetKeyState(k) & CoreVirtualKeyStates::Down) == CoreVirtualKeyStates::Down;
        };
        if (down(VirtualKey::Shift) || down(VirtualKey::LeftShift) || down(VirtualKey::RightShift)) mods |= 0x01;
        if (down(VirtualKey::Control) || down(VirtualKey::LeftControl) || down(VirtualKey::RightControl)) mods |= 0x02;
        if (down(VirtualKey::Menu) || down(VirtualKey::LeftMenu) || down(VirtualKey::RightMenu)) mods |= 0x04;
        if (down(VirtualKey::LeftWindows) || down(VirtualKey::RightWindows)) mods |= 0x08;
    } catch (const hresult_error&) {}
    return mods;
}

std::string encodeUtf8Char(std::uint32_t cp) {
    std::string out;
    if (cp < 0x80) {
        out.push_back(static_cast<char>(cp));
    } else if (cp < 0x800) {
        out.push_back(static_cast<char>(0xC0 | (cp >> 6)));
        out.push_back(static_cast<char>(0x80 | (cp & 0x3F)));
    } else if (cp < 0x10000) {
        out.push_back(static_cast<char>(0xE0 | (cp >> 12)));
        out.push_back(static_cast<char>(0x80 | ((cp >> 6) & 0x3F)));
        out.push_back(static_cast<char>(0x80 | (cp & 0x3F)));
    } else if (cp <= 0x10FFFF) {
        out.push_back(static_cast<char>(0xF0 | (cp >> 18)));
        out.push_back(static_cast<char>(0x80 | ((cp >> 12) & 0x3F)));
        out.push_back(static_cast<char>(0x80 | ((cp >> 6) & 0x3F)));
        out.push_back(static_cast<char>(0x80 | (cp & 0x3F)));
    }
    return out;
}

// Translates raw Xbox controller buttons + left stick into repeated egui navigation events.
class UiPadNavigator {
public:
    void reset() noexcept {
        prevButtons_ = 0;
        prevDirs_ = 0;
        repeatDir_ = 0;
        repeatAtUs_ = 0;
    }

    void syncHeld(const PadSample& pad) noexcept {
        constexpr int kStickThreshold = 16000;
        prevButtons_ = pad.buttons;
        prevDirs_ = pad.buttons & (xjar::pad::kUp | xjar::pad::kDown | xjar::pad::kLeft | xjar::pad::kRight);
        if ((prevDirs_ & (xjar::pad::kUp | xjar::pad::kDown | xjar::pad::kLeft | xjar::pad::kRight)) == 0) {
            const int ax = std::abs(static_cast<int>(pad.lx));
            const int ay = std::abs(static_cast<int>(pad.ly));
            if (ax > kStickThreshold && ax >= ay) {
                prevDirs_ |= pad.lx < 0 ? xjar::pad::kLeft : xjar::pad::kRight;
            } else if (ay > kStickThreshold) {
                prevDirs_ |= pad.ly > 0 ? xjar::pad::kUp : xjar::pad::kDown;
            }
        }
        repeatDir_ = 0;
        repeatAtUs_ = 0;
    }

    void update(XjarEngine* engine, const PadSample& pad, std::uint64_t nowUs) noexcept {
        if (!engine || !pad.connected) {
            reset();
            return;
        }
        // D-pad takes priority; left stick uses dominant-axis filtering to prevent diagonal jumps.
        constexpr int kStickThreshold = 16000;
        std::uint32_t dirs = pad.buttons & (xjar::pad::kUp | xjar::pad::kDown | xjar::pad::kLeft | xjar::pad::kRight);
        if (dirs == 0) {
            const int ax = std::abs(static_cast<int>(pad.lx));
            const int ay = std::abs(static_cast<int>(pad.ly));
            if (ax > kStickThreshold && ax >= ay) {
                dirs |= pad.lx < 0 ? xjar::pad::kLeft : xjar::pad::kRight;
            } else if (ay > kStickThreshold) {
                dirs |= pad.ly > 0 ? xjar::pad::kUp : xjar::pad::kDown;
            }
        }

        const std::pair<std::uint32_t, std::uint32_t> kDirMap[] = {
            {xjar::pad::kUp, XJAR_NAV_UP},
            {xjar::pad::kDown, XJAR_NAV_DOWN},
            {xjar::pad::kLeft, XJAR_NAV_LEFT},
            {xjar::pad::kRight, XJAR_NAV_RIGHT},
        };
        for (const auto& [bit, nav] : kDirMap) {
            const bool isDown = (dirs & bit) != 0;
            const bool wasDown = (prevDirs_ & bit) != 0;
            if (isDown && !wasDown) {
                xjar_push_nav_key(engine, nav, true, false);
                repeatDir_ = bit;
                repeatAtUs_ = nowUs + 260000ULL; // initial repeat delay (matches XNOW Play)
            } else if (!isDown && wasDown) {
                xjar_push_nav_key(engine, nav, false, false);
                if (repeatDir_ == bit) repeatDir_ = 0;
            } else if (isDown && repeatDir_ == bit && nowUs >= repeatAtUs_) {
                xjar_push_nav_key(engine, nav, true, true);
                repeatAtUs_ = nowUs + 85000ULL;
            }
        }
        prevDirs_ = dirs;

        const std::pair<std::uint32_t, std::uint32_t> kBtnMap[] = {
            {xjar::pad::kA, XJAR_NAV_CONFIRM},
            {xjar::pad::kB, XJAR_NAV_BACK},
            {xjar::pad::kX, XJAR_NAV_X},
            {xjar::pad::kY, XJAR_NAV_Y},
            {xjar::pad::kLB, XJAR_NAV_LB},
            {xjar::pad::kRB, XJAR_NAV_RB},
            {xjar::pad::kStart, XJAR_NAV_MENU},
            {xjar::pad::kBack, XJAR_NAV_VIEW},
        };
        for (const auto& [bit, nav] : kBtnMap) {
            const bool isDown = (pad.buttons & bit) != 0;
            const bool wasDown = (prevButtons_ & bit) != 0;
            if (isDown != wasDown) {
                xjar_push_nav_key(engine, nav, isDown, false);
            }
        }
        prevButtons_ = pad.buttons;
    }

private:
    std::uint32_t prevButtons_ = 0;
    std::uint32_t prevDirs_ = 0;
    std::uint32_t repeatDir_ = 0;
    std::uint64_t repeatAtUs_ = 0;
};

struct RumbleState {
    double low = 0.0;
    double high = 0.0;
    double leftTrigger = 0.0;
    double rightTrigger = 0.0;
    bool dirty = false;
    std::uint64_t updatedAtUs = 0;
};

struct View : implements<View, IFrameworkViewSource, IFrameworkView> {
    IFrameworkView CreateView() { return *this; }

    void Initialize(const CoreApplicationView& view) {
        view.Activated([](auto&&, auto&&) { CoreWindow::GetForCurrentThread().Activate(); });
        CoreApplication::Suspending([this](auto&&, const SuspendingEventArgs& args) {
            std::lock_guard guard(suspendLock_);
            suspend_ = args.SuspendingOperation().GetDeferral();
            suspending_ = true;
        });
        CoreApplication::Resuming([this](auto&&, auto&&) { resumed_ = true; });
        CoreApplication::EnteredBackground([this](auto&&, auto&&) {
            inBackground_.store(true, std::memory_order_release);
            xjar::logNote("APP entered background");
        });
        CoreApplication::LeavingBackground([this](auto&&, auto&&) {
            inBackground_.store(false, std::memory_order_release);
            leavingBackground_.store(true, std::memory_order_release);
            xjar::logNote("APP leaving background");
        });
        inputWake_ = CreateEventExW(nullptr, nullptr, 0, EVENT_MODIFY_STATE | SYNCHRONIZE);
        try {
            padAddedToken_ = Gamepad::GamepadAdded([this](auto&&, auto&&) {
                uiPadsDirty_.store(true, std::memory_order_release);
                inputPadsDirty_.store(true, std::memory_order_release);
            });
            padRemovedToken_ = Gamepad::GamepadRemoved([this](auto&&, auto&&) {
                uiPadsDirty_.store(true, std::memory_order_release);
                inputPadsDirty_.store(true, std::memory_order_release);
            });
            padEventsRegistered_ = true;
        } catch (const hresult_error&) {}
        uiSounds_.init();
        try {
            // HDMI mode switches and Xbox audio settings can replace the default device mid-stream.
            audioDeviceToken_ = Windows::Media::Devices::MediaDevice::DefaultAudioRenderDeviceChanged(
                [this](auto&&, auto&&) {
                    xjar::logNote("AUDIO default device changed");
                    audio_.deviceChanged();
                    uiSounds_.deviceChanged();
                });
        } catch (const hresult_error&) {}
        createRenderer();
    }

    void SetWindow(const CoreWindow& window) {
        window.Closed([this](auto&&, auto&&) {
            xjar::logNote("APP window closed");
            closed_ = true;
        });
        window.Activated([this](auto&&, const WindowActivatedEventArgs& args) {
            const auto state = args.WindowActivationState();
            const bool active = state != CoreWindowActivationState::Deactivated;
            windowActive_.store(active, std::memory_order_release);
            char note[96];
            std::snprintf(note, sizeof(note), "APP window activated=%d state=%d",
                active ? 1 : 0, static_cast<int>(state));
            xjar::logNote(note);
            if (!active) keyboard_.hide();
        });
        window.KeyDown([this](CoreWindow const& w, KeyEventArgs const& args) {
            if (!engine_ || keyboard_.visible()) return;
            const auto vk = static_cast<std::uint16_t>(args.VirtualKey());
            if (xjar_wants_game_input(engine_)) {
                xjar_push_key(engine_, vk, true, currentKeyModifiers(w));
                args.Handled(true);
            } else {
                forwardUiKey(args.VirtualKey(), true, args.KeyStatus().WasKeyDown);
            }
        });
        window.KeyUp([this](CoreWindow const& w, KeyEventArgs const& args) {
            if (!engine_ || keyboard_.visible()) return;
            const auto vk = static_cast<std::uint16_t>(args.VirtualKey());
            if (xjar_wants_game_input(engine_)) {
                xjar_push_key(engine_, vk, false, currentKeyModifiers(w));
                args.Handled(true);
            } else {
                forwardUiKey(args.VirtualKey(), false, false);
            }
        });
        window.CharacterReceived([this](CoreWindow const&, CharacterReceivedEventArgs const& args) {
            if (!engine_ || keyboard_.visible()) return;
            const auto ch = args.KeyCode();
            if (ch >= 0x20 && ch != 0x7F) {
                const auto utf8 = encodeUtf8Char(ch);
                xjar_push_text(engine_, utf8.c_str());
            }
        });
        window.PointerPressed([this](CoreWindow const&, PointerEventArgs const& args) {
            if (!engine_ || !xjar_wants_game_input(engine_)) return;
            const auto props = args.CurrentPoint().Properties();
            if (props.IsLeftButtonPressed()) xjar_push_mouse_button(engine_, 1, true);
            if (props.IsMiddleButtonPressed()) xjar_push_mouse_button(engine_, 2, true);
            if (props.IsRightButtonPressed()) xjar_push_mouse_button(engine_, 3, true);
            if (props.IsXButton1Pressed()) xjar_push_mouse_button(engine_, 4, true);
            if (props.IsXButton2Pressed()) xjar_push_mouse_button(engine_, 5, true);
        });
        window.PointerReleased([this](CoreWindow const&, PointerEventArgs const& args) {
            if (!engine_ || !xjar_wants_game_input(engine_)) return;
            const auto kind = args.CurrentPoint().Properties().PointerUpdateKind();
            using K = Windows::UI::Input::PointerUpdateKind;
            if (kind == K::LeftButtonReleased) xjar_push_mouse_button(engine_, 1, false);
            else if (kind == K::MiddleButtonReleased) xjar_push_mouse_button(engine_, 2, false);
            else if (kind == K::RightButtonReleased) xjar_push_mouse_button(engine_, 3, false);
            else if (kind == K::XButton1Released) xjar_push_mouse_button(engine_, 4, false);
            else if (kind == K::XButton2Released) xjar_push_mouse_button(engine_, 5, false);
        });
        window.PointerWheelChanged([this](CoreWindow const&, PointerEventArgs const& args) {
            if (!engine_ || !xjar_wants_game_input(engine_)) return;
            const int delta = args.CurrentPoint().Properties().MouseWheelDelta();
            if (delta != 0) xjar_push_mouse_scroll(engine_, static_cast<std::int16_t>(std::clamp(delta, -32767, 32767)));
        });
        try {
            if (auto mouse = MouseDevice::GetForCurrentView()) {
                mouse.MouseMoved([this](MouseDevice const&, MouseEventArgs const& args) {
                    if (!engine_ || !xjar_wants_game_input(engine_)) return;
                    const auto d = args.MouseDelta();
                    if (d.X != 0 || d.Y != 0) {
                        xjar_push_mouse_move(engine_,
                            static_cast<std::int16_t>(std::clamp(d.X, -32767, 32767)),
                            static_cast<std::int16_t>(std::clamp(d.Y, -32767, 32767)));
                    }
                });
            }
        } catch (const hresult_error&) {}

        window.PointerCursor(nullptr);
        window_ = window;
        keyboard_.attach(window);
        attachRenderer();
        startEngine();
    }

    void Load(const hstring&) {}

    void Uninitialize() {
        releaseExtendedExecution();
        stopInputThread();
        if (padEventsRegistered_) {
            try {
                Gamepad::GamepadAdded(padAddedToken_);
                Gamepad::GamepadRemoved(padRemovedToken_);
            } catch (const hresult_error&) {}
            padEventsRegistered_ = false;
        }
        destroyEngine();
        if (audioDeviceToken_) {
            try {
                Windows::Media::Devices::MediaDevice::DefaultAudioRenderDeviceChanged(audioDeviceToken_);
            } catch (const hresult_error&) {}
            audioDeviceToken_ = {};
        }
        uiSounds_.shutdown();
        if (inputWake_) {
            CloseHandle(inputWake_);
            inputWake_ = nullptr;
        }
    }

    void Run() {
        SystemNavigationManager::GetForCurrentView().BackRequested(
            [](auto&&, const BackRequestedEventArgs& e) { e.Handled(true); });
        Windows::UI::ViewManagement::ApplicationView::GetForCurrentView().SetDesiredBoundsMode(
            Windows::UI::ViewManagement::ApplicationViewBoundsMode::UseCoreWindow);

        const auto dispatcher = CoreWindow::GetForCurrentThread().Dispatcher();
        while (!closed_) {
            if (streaming_ && !inBackground_.load(std::memory_order_acquire) && !appSuspended_ && decoder_) {
                decoder_->waitForFrame(4u);
            }
            xjar::phase = "events";
            dispatcher.ProcessEvents(CoreProcessEventsOption::ProcessAllIfPresent);
            if (suspending_.exchange(false)) suspend();
            if (resumed_.exchange(false)) resumeFromSuspend();
            if (leavingBackground_.exchange(false)) {
                if (appSuspended_) resumeFromSuspend();
                nextDisplayCheck_ = 0;
            }
            if (engine_ && !appSuspended_ && !inBackground_.load(std::memory_order_acquire)) {
                guardedStep();
            } else {
                if (inBackground_.load(std::memory_order_acquire)) {
                    setGameInputGate(false, 0);
                }
                std::this_thread::sleep_for(std::chrono::milliseconds(16));
            }
        }
        releaseExtendedExecution();
        stopInputThread();
        matchDisplay(0, 0, false);
        destroyEngine();
    }

private:
    void forwardUiKey(VirtualKey vk, bool pressed, bool repeat) noexcept {
        if (!engine_) return;
        std::uint32_t nav = 0;
        switch (vk) {
            case VirtualKey::Up: nav = XJAR_NAV_UP; break;
            case VirtualKey::Down: nav = XJAR_NAV_DOWN; break;
            case VirtualKey::Left: nav = XJAR_NAV_LEFT; break;
            case VirtualKey::Right: nav = XJAR_NAV_RIGHT; break;
            case VirtualKey::Enter: nav = XJAR_NAV_CONFIRM; break;
            case VirtualKey::Escape: nav = XJAR_NAV_BACK; break;
            case VirtualKey::Back: nav = XJAR_NAV_BACKSPACE; break;
            case VirtualKey::Delete: nav = XJAR_NAV_DELETE; break;
            case VirtualKey::Tab: nav = XJAR_NAV_VIEW; break;
            default: return;
        }
        xjar_push_nav_key(engine_, nav, pressed, repeat);
    }

    void createRenderer() {
        renderer_ = std::make_unique<Renderer>();
        decoder_ = std::make_unique<VideoDecoder>(renderer_->device());
    }

    void attachRenderer() {
        displayInfo_ = detectDisplayInfo();
        displayInfo_.supports_av1 = VideoDecoder::probeAv1(renderer_->device().get());
        const auto size = clampedDisplaySize(displayInfo_);
        renderer_->attach(reinterpret_cast<::IUnknown*>(get_abi(window_)), size.width, size.height);
        displayInfo_.supports_vrr = renderer_->tearingSupported();
    }

    void startEngine() {
        stopInputThread();
        destroyEngine();
        refreshDisplayInfo(displayInfo_);
        displayInfo_.supports_vrr = renderer_->tearingSupported();
        displayInfo_.supports_av1 = VideoDecoder::probeAv1(renderer_->device().get());
        nextDisplayCheck_ = 0;
        streaming_ = false;
        hdrSignal_ = false;
        appSuspended_ = false;
        displayMode_ = {};
        requestedDisplay_ = {};
        uiNav_.reset();

        XjarCallbacks cb{};
        cb.user = this;
        cb.log = [](void*, std::uint32_t level, const char* msg) {
            if (!msg) return;
            char line[512];
            const char* tag = level >= 2 ? "ERR " : level == 1 ? "WARN " : "";
            std::snprintf(line, sizeof(line), "CORE %s%s", tag, msg);
            xjar::logNote(line);
        };
        cb.video_setup = [](void* u, std::uint32_t codec, std::uint32_t w, std::uint32_t h,
                            std::uint32_t fps, bool hdr10) -> bool {
            auto* self = static_cast<View*>(u);
            return self->decoder_ && self->decoder_->open(codec, w, h, fps, hdr10);
        };
        cb.video_submit = [](void* u, const std::uint8_t* data, std::size_t len, bool isIdr,
                             std::uint64_t ptsUs) -> bool {
            auto* self = static_cast<View*>(u);
            return self->decoder_ && self->decoder_->submit(data, len, isIdr, ptsUs);
        };
        cb.video_stop = [](void* u) {
            auto* self = static_cast<View*>(u);
            if (self->decoder_) self->decoder_->close();
        };
        cb.audio_init = [](void* u, const XjarAudioConfig* cfg) -> bool {
            auto* self = static_cast<View*>(u);
            return cfg && self->audio_.init(*cfg);
        };
        cb.audio_play = [](void* u, const std::uint8_t* data, std::size_t len) {
            auto* self = static_cast<View*>(u);
            self->audio_.playPacket(data, len);
        };
        cb.audio_stop = [](void* u) {
            auto* self = static_cast<View*>(u);
            self->audio_.stop();
        };
        cb.rumble = [](void* u, std::uint16_t slot, std::uint16_t low, std::uint16_t high,
                       std::uint16_t lt, std::uint16_t rt) {
            auto* self = static_cast<View*>(u);
            if (slot >= self->rumbles_.size()) return;
            std::lock_guard g(self->rumbleLock_);
            auto& r = self->rumbles_[slot];
            r.low = low / 65535.0;
            r.high = high / 65535.0;
            r.leftTrigger = lt / 65535.0;
            r.rightTrigger = rt / 65535.0;
            r.dirty = true;
            r.updatedAtUs = xjar::clockUs();
        };
        cb.request_display_mode = [](void* u, std::uint32_t /*w*/, std::uint32_t h,
                                     std::uint32_t fps, bool hdr, bool /*vrr*/) {
            auto* self = static_cast<View*>(u);
            std::lock_guard g(self->modeLock_);
            self->requestedDisplay_ = {static_cast<int>(fps), static_cast<int>(h), hdr};
        };
        cb.osk_show = [](void* u, const char* initial, float x, float y, float w, float h) {
            auto* self = static_cast<View*>(u);
            self->keyboard_.show(initial ? initial : "", x, y, w, h);
        };
        cb.osk_hide = [](void* u) {
            auto* self = static_cast<View*>(u);
            self->keyboard_.hide();
        };
        cb.ui_sound = [](void* u, std::uint32_t cue) {
            auto* self = static_cast<View*>(u);
            self->uiSounds_.play(cue);
        };

        engine_ = xjar_create(xjar::localFolder(), &displayInfo_, &cb);
        startInputThread();
    }

    void destroyEngine() {
        if (engine_) {
            xjar_destroy(engine_);
            engine_ = nullptr;
        }
        audio_.stop();
        if (decoder_) decoder_->close();
    }

    void requestExtendedExecution() try {
        if (extended_) return;
        ExtendedExecutionSession session;
        session.Reason(ExtendedExecutionReason::Unspecified);
        session.Description(L"Keep game stream alive while visiting Xbox settings");
        session.Revoked([](auto&&, const ExtendedExecutionRevokedEventArgs&) {
            xjar::logNote("APP background extended execution revoked");
        });
        extended_ = session;
        auto op = session.RequestExtensionAsync();
        op.Completed([](auto&& async, Windows::Foundation::AsyncStatus status) {
            if (status == Windows::Foundation::AsyncStatus::Completed &&
                async.GetResults() == ExtendedExecutionResult::Allowed) {
                xjar::logNote("APP background extended execution allowed");
            }
        });
    } catch (const hresult_error&) {}

    void releaseExtendedExecution() noexcept try {
        if (extended_) {
            extended_.Close();
            extended_ = nullptr;
        }
    } catch (const hresult_error&) {}

    void guardedStep() {
        HRESULT code = S_OK;
        try {
            step();
            failingSince_ = 0;
            if (rebuilds_ && xjar::clockUs() - rebuiltAt_ > 60'000'000ULL) rebuilds_ = 0;
            return;
        } catch (...) {
            code = to_hresult();
        }
        const auto now = xjar::clockUs();
        const bool lost = renderer_->deviceLost();
        if (!failingSince_) {
            failingSince_ = now;
            char note[144];
            std::snprintf(note, sizeof(note), "RENDER failed hr=0x%08x device_lost=%d phase=%s",
                static_cast<unsigned>(code), lost ? 1 : 0, xjar::phase);
            xjar::logNote(note);
        }
        if (lost || now - failingSince_ > 5'000'000ULL) rebuild();
        else std::this_thread::sleep_for(std::chrono::milliseconds(16));
    }

    void rebuild() {
        if (++rebuilds_ > 3) {
            throw hresult_error(DXGI_ERROR_DEVICE_REMOVED, L"The graphics device keeps failing");
        }
        xjar::logNote("RENDER rebuilding after device loss");
        releaseExtendedExecution();
        stopInputThread();
        destroyEngine();
        matchDisplay(0, 0, false);
        displayMode_ = {};
        for (int tries = 0;; ++tries) {
            decoder_.reset();
            renderer_.reset();
            try {
                createRenderer();
                attachRenderer();
                break;
            } catch (const hresult_error&) {
                if (tries == 9) throw;
            }
            std::this_thread::sleep_for(std::chrono::milliseconds(300));
        }
        failingSince_ = 0;
        rebuiltAt_ = xjar::clockUs();
        startEngine();
    }

    void step() {
        const auto now = xjar::clockUs();
        const bool checkDisplay = now >= nextDisplayCheck_ && (!streaming_ || now < settleUntil_);
        if (checkDisplay) {
            xjar::phase = "HDMI";
            const auto prevHdr = displayInfo_.hdr_active;
            refreshDisplayInfo(displayInfo_);
            displayInfo_.supports_vrr = renderer_->tearingSupported();
            if (displayInfo_.hdr_active != prevHdr) renderer_->notifyDisplayChanged();
            const auto size = clampedDisplaySize(displayInfo_);
            renderer_->resize(size.width, size.height);
            xjar_set_display(engine_, &displayInfo_);
            nextDisplayCheck_ = now + 3'000'000ULL;
        }

        // Poll native Xbox OSK events and deliver full text / submit / cancel into xjar-core.
        xjar::phase = "keyboard";
        if (const auto kev = keyboard_.poll(); kev.changed || kev.submitted || kev.cancelled) {
            if (kev.changed) {
                xjar_set_osk_text(engine_, kev.fullText.c_str());
            }
            if (kev.submitted) xjar_osk_closed(engine_, true);
            else if (kev.cancelled) xjar_osk_closed(engine_, false);
        }

        // Refresh console clock once per second for the top-right header.
        if (now >= clockRefreshAt_) {
            const auto text = queryClockText();
            if (text != clockText_) {
                clockText_ = text;
                xjar_set_clock(engine_, clockText_.c_str());
            }
            if (streaming_) {
                const auto audio = audio_.status();
                xjar_note_audio(engine_, audio.decoded, audio.audible, audio.playing);
            }
            clockRefreshAt_ = now + 1'000'000ULL;
        }

        // Refresh UI controller list only on GamepadAdded / GamepadRemoved or read error.
        xjar::phase = "navigation";
        const bool focused = windowActive_.load(std::memory_order_acquire);
        if (focused && uiPadsDirty_.exchange(false, std::memory_order_acq_rel)) {
            try {
                const auto pads = Gamepad::Gamepads();
                const std::uint32_t count = std::min<std::uint32_t>(pads.Size(), 4u);
                for (std::uint32_t i = 0; i < 4; ++i) {
                    uiPads_[i] = i < count ? pads.GetAt(i) : Gamepad{nullptr};
                }
            } catch (const hresult_error&) {
                uiPads_ = {nullptr, nullptr, nullptr, nullptr};
                uiPadsDirty_.store(true, std::memory_order_release);
            }
        }

        PadSample pad0{};
        PadSample navPad{};
        if (focused) {
            for (std::uint32_t i = 0; i < 4; ++i) {
                if (!uiPads_[i]) continue;
                try {
                    const auto s = readReading(uiPads_[i], 0);
                    if (i == 0) pad0 = s;
                    if (!navPad.connected) {
                        navPad = s;
                    } else {
                        navPad.buttons |= s.buttons;
                        if (std::abs(s.lx) > std::abs(navPad.lx)) navPad.lx = s.lx;
                        if (std::abs(s.ly) > std::abs(navPad.ly)) navPad.ly = s.ly;
                    }
                } catch (const hresult_error&) {
                    uiPads_[i] = nullptr;
                    uiPadsDirty_.store(true, std::memory_order_release);
                }
            }
        }

        // Require holding View + Menu together for 2 seconds to toggle the Quick Menu.
        constexpr std::uint64_t kChordHoldUs = 2'000'000ULL;
        constexpr std::uint64_t kChordHintDelayUs = 250'000ULL;
        const bool chordDown = focused && streaming_ && navPad.connected &&
            ((navPad.buttons & xjar::pad::kChord) == xjar::pad::kChord);
        if (chordDown) {
            if (!chordWasDown_) {
                chordSinceUs_ = now;
                chordFired_ = false;
            }
            const auto elapsed = now >= chordSinceUs_ ? (now - chordSinceUs_) : 0ULL;
            if (!chordFired_) {
                if (elapsed >= kChordHoldUs) {
                    chordFired_ = true;
                    if (lastChordProgress_ != 0.0f) {
                        xjar_set_chord_hold_progress(engine_, 0.0f);
                        lastChordProgress_ = 0.0f;
                    }
                    if (xjar_is_streaming(engine_)) {
                        xjar_toggle_control_center(engine_);
                        uiNav_.syncHeld(navPad);
                    }
                } else if (elapsed >= kChordHintDelayUs) {
                    const float progress = std::clamp(
                        static_cast<float>(elapsed) / static_cast<float>(kChordHoldUs), 0.0f, 1.0f);
                    xjar_set_chord_hold_progress(engine_, progress);
                    lastChordProgress_ = progress;
                }
            }
        } else {
            chordSinceUs_ = 0;
            chordFired_ = false;
            if (lastChordProgress_ != 0.0f) {
                xjar_set_chord_hold_progress(engine_, 0.0f);
                lastChordProgress_ = 0.0f;
            }
        }
        chordWasDown_ = chordDown;

        // Direct controller chord LB + RB + View (0.25s hold) enters interactive Alt+Tab Window Switcher.
        constexpr std::uint64_t kAltTabHoldUs = 250'000ULL;
        const bool altTabDown = focused && streaming_ && navPad.connected && !chordDown &&
            ((navPad.buttons & xjar::pad::kAltTabChord) == xjar::pad::kAltTabChord);
        if (altTabDown) {
            if (!altTabWasDown_) {
                altTabSinceUs_ = now;
                altTabFired_ = false;
            }
            if (!altTabFired_ && now >= altTabSinceUs_ && (now - altTabSinceUs_) >= kAltTabHoldUs) {
                altTabFired_ = true;
                if (xjar_is_streaming(engine_)) {
                    xjar_trigger_alt_tab(engine_);
                    uiNav_.syncHeld(navPad);
                }
            }
        } else {
            altTabSinceUs_ = 0;
            altTabFired_ = false;
        }
        altTabWasDown_ = altTabDown;

        const bool wantGame = focused && xjar_wants_game_input(engine_);
        const bool leftGame = prevWantGame_ && !wantGame;
        prevWantGame_ = wantGame;
        setGameInputGate(wantGame, pad0.buttons);
        if (leftGame) {
            uiNav_.syncHeld(navPad);
        }
        if (focused && !wantGame && !keyboard_.visible()) {
            uiNav_.update(engine_, navPad, now);
        } else {
            uiNav_.reset();
        }

        // Run XJAR TV UI / stream overlay tick on the exact 1920x1080 logical grid (matching XNOW Play).
        xjar::phase = "tick";
        const auto screenW = static_cast<std::uint32_t>(renderer_->width());
        const auto screenH = static_cast<std::uint32_t>(renderer_->height());
        const float ppp = std::max(0.5f, renderer_->height() / 1080.0f);
        keyboard_.setLogicalScreenSize(renderer_->width() / ppp, renderer_->height() / ppp);

        XjarFrame frame{};
        xjar_tick(engine_, screenW, screenH, ppp, static_cast<double>(now) * 1e-6, &frame);
        inputDeadzone_.store(static_cast<int>(std::clamp(frame.deadzone_pct, 0u, 30u)), std::memory_order_relaxed);
        inputVibration_.store(frame.vibration_enabled, std::memory_order_relaxed);

        const bool streaming = frame.streaming;
        const bool started = streaming && !streaming_;
        if (streaming != streaming_) {
            noteMemory(started ? "game shown" : "game left");
            if (streaming) {
                requestExtendedExecution();
                xjar::raiseThreadPriority(1);
            } else {
                xjar::raiseThreadPriority(0);
                releaseExtendedExecution();
                hdrSignal_ = false;
                hadOverlayMeshes_ = false;
            }
        }
        streaming_ = streaming;

        // Match HDMI mode on UI thread when stream starts/ends, sync mode changes, or HDR10 frames arrive.
        std::tuple<int, int, bool> reqMode{};
        {
            std::lock_guard g(modeLock_);
            reqMode = requestedDisplay_;
        }
        const int targetFps = !streaming ? 0
            : (frame.fast_refresh_requested
                ? std::max(120, std::get<0>(reqMode))
                : std::get<0>(reqMode));
        const int targetH = streaming ? std::get<1>(reqMode) : 0;
        // Only switch HDMI into HDR10 once an actual HDR10 decoded frame arrives (matches XNOW Play).
        const bool targetHdr = streaming && hdrSignal_;
        const std::tuple<int, int, bool> mode{targetFps, targetH, targetHdr};
        if (mode != displayMode_ || checkDisplay) {
            if (mode != displayMode_) {
                nextDisplayCheck_ = now + 1'000'000ULL;
                settleUntil_ = now + 15'000'000ULL;
            }
            xjar::phase = "HDMI";
            displayMode_ = mode;
            matchDisplay(std::get<0>(mode), std::get<1>(mode), std::get<2>(mode));
        }

        // Preserve VRR cadence: only redraw while streaming when a fresh decoded frame arrived,
        // the overlay visibly changed/animated, meshes were cleared, or 500 ms passed.
        if (streaming && !started && !decoder_->hasFrame() && !frame.overlay_dirty &&
            !(frame.mesh_count == 0 && hadOverlayMeshes_) && now < drawnAt_ + 500'000ULL) {
            return;
        }

        const auto drawn = renderer_->draw(frame, *decoder_);
        drawnAt_ = now;
        hadOverlayMeshes_ = (frame.mesh_count > 0);

        if (streaming && drawn.hdr != hdrSignal_) {
            hdrSignal_ = drawn.hdr;
            xjar::logNote(drawn.hdr ? "VIDEO HDR10 (SMPTE 2084) stream detected" : "VIDEO SDR stream detected");
            const std::tuple<int, int, bool> nextMode{targetFps, targetH, hdrSignal_};
            if (nextMode != displayMode_) {
                nextDisplayCheck_ = now + 1'000'000ULL;
                settleUntil_ = now + 15'000'000ULL;
                xjar::phase = "HDMI";
                displayMode_ = nextMode;
                matchDisplay(std::get<0>(nextMode), std::get<1>(nextMode), std::get<2>(nextMode));
            }
        }

        if (drawn.freshFrame) {
            const auto shown = xjar::clockUs();
            const std::uint32_t renderUs = (drawn.decodedAtUs && shown >= drawn.decodedAtUs)
                ? static_cast<std::uint32_t>(std::min<std::uint64_t>(shown - drawn.decodedAtUs, 1'000'000ULL))
                : 0u;
            xjar_note_frame_presented(engine_, renderUs, renderer_->hdrOutput(), drawn.tearingActive);
        }
    }

    void setGameInputGate(bool on, std::uint32_t buttonsDown) {
        std::lock_guard guard(gateLock_);
        if (gate_.isOpen() == on) return;
        if (on) {
            gate_.open(buttonsDown);
            if (inputWake_) SetEvent(inputWake_);
            return;
        }
        gate_.close();
        if (engine_) {
            // Send neutral frame so games never stick on held buttons when Control Center opens.
            xjar_push_gamepad(engine_, 0, 0x0001, 0, 0, 0, 0, 0, 0, 0);
        }
    }

    void startInputThread() {
        stopInput_.store(false, std::memory_order_relaxed);
        inputThread_ = std::thread([this] { inputLoop(); });
    }

    void stopInputThread() {
        stopInput_.store(true, std::memory_order_release);
        if (inputWake_) SetEvent(inputWake_);
        if (inputThread_.joinable()) inputThread_.join();
        std::lock_guard guard(gateLock_);
        gate_.close();
    }

    // Dedicated 250 Hz high-priority WGI controller polling thread (up to 4 Xbox controllers + impulse triggers).
    void inputLoop() {
        xjar::phase = "controller";
        init_apartment(apartment_type::multi_threaded);
        xjar::raiseThreadPriority(2);
        HANDLE timer = CreateWaitableTimerExW(
            nullptr, nullptr, 2 /* CREATE_WAITABLE_TIMER_HIGH_RESOLUTION */, TIMER_ALL_ACCESS);

        struct SentPad {
            bool valid = false;
            std::uint16_t activeMask = 0;
            std::uint32_t buttons = 0;
            std::uint8_t lt = 0, rt = 0;
            std::int16_t lx = 0, ly = 0, rx = 0, ry = 0;
            std::uint64_t sentAtUs = 0;
        };
        std::array<Gamepad, 4> cachedPads{nullptr, nullptr, nullptr, nullptr};
        std::array<SentPad, 4> lastSent{};

        auto quietAll = [&] {
            for (auto& p : cachedPads) {
                if (p) vibrate(p, {});
            }
        };

        while (!stopInput_.load(std::memory_order_acquire)) {
            bool playing = false;
            {
                std::lock_guard guard(gateLock_);
                playing = gate_.isOpen();
            }
            if (!playing) {
                quietAll();
                cachedPads = {nullptr, nullptr, nullptr, nullptr};
                lastSent = {};
                inputPadsDirty_.store(true, std::memory_order_release);
                if (inputWake_) WaitForSingleObjectEx(inputWake_, 200, FALSE);
                else std::this_thread::sleep_for(std::chrono::milliseconds(16));
                continue;
            }

            const auto now = xjar::clockUs();
            if (inputPadsDirty_.exchange(false, std::memory_order_acq_rel)) {
                try {
                    const auto pads = Gamepad::Gamepads();
                    const std::uint32_t count = std::min<std::uint32_t>(pads.Size(), 4u);
                    for (std::uint32_t i = 0; i < 4; ++i) {
                        cachedPads[i] = i < count ? pads.GetAt(i) : Gamepad{nullptr};
                        if (!cachedPads[i]) lastSent[i].valid = false;
                    }
                } catch (const hresult_error&) {
                    cachedPads = {nullptr, nullptr, nullptr, nullptr};
                    lastSent = {};
                    inputPadsDirty_.store(true, std::memory_order_release);
                }
            }

            std::uint16_t activeMask = 0;
            for (std::uint8_t i = 0; i < 4; ++i) {
                if (cachedPads[i]) activeMask |= static_cast<std::uint16_t>(1u << i);
            }

            const int deadzone = inputDeadzone_.load(std::memory_order_relaxed);
            const bool rumbleOn = inputVibration_.load(std::memory_order_relaxed);
            for (std::uint8_t i = 0; i < 4; ++i) {
                if (!cachedPads[i]) continue;
                try {
                    auto sample = readReading(cachedPads[i], deadzone);
                    std::uint32_t buttons = sample.buttons;
                    {
                        std::lock_guard guard(gateLock_);
                        playing = gate_.isOpen();
                        if (!playing) break;
                        if (i == 0) buttons = gate_.filter(buttons);
                    }
                    auto& prev = lastSent[i];
                    const bool changed = !prev.valid ||
                        prev.activeMask != activeMask ||
                        prev.buttons != buttons ||
                        prev.lt != sample.lt || prev.rt != sample.rt ||
                        prev.lx != sample.lx || prev.ly != sample.ly ||
                        prev.rx != sample.rx || prev.ry != sample.ry;
                    if (engine_ && (changed || now >= prev.sentAtUs + 250'000ULL)) {
                        xjar_push_gamepad(engine_, i, activeMask, buttons,
                            sample.lt, sample.rt, sample.lx, sample.ly, sample.rx, sample.ry);
                        prev = {true, activeMask, buttons, sample.lt, sample.rt,
                                sample.lx, sample.ly, sample.rx, sample.ry, now};
                    }
                } catch (const hresult_error&) {
                    cachedPads[i] = nullptr;
                    lastSent[i].valid = false;
                }
            }

            // Apply pending main motor & impulse trigger vibration.
            {
                std::lock_guard g(rumbleLock_);
                for (std::uint8_t i = 0; i < 4; ++i) {
                    if (!cachedPads[i]) continue;
                    auto& r = rumbles_[i];
                    if (!rumbleOn) {
                        if (r.dirty || r.low > 0 || r.high > 0 || r.leftTrigger > 0 || r.rightTrigger > 0) {
                            r.low = r.high = r.leftTrigger = r.rightTrigger = 0.0;
                            r.dirty = false;
                            vibrate(cachedPads[i], {});
                        }
                    } else if (r.dirty) {
                        vibrate(cachedPads[i], {r.low, r.high, r.leftTrigger, r.rightTrigger});
                        r.dirty = false;
                    } else if ((r.low > 0 || r.high > 0 || r.leftTrigger > 0 || r.rightTrigger > 0) &&
                               now - r.updatedAtUs > 5'000'000ULL) {
                        r.low = r.high = r.leftTrigger = r.rightTrigger = 0.0;
                        vibrate(cachedPads[i], {});
                    }
                }
            }

            if (timer) {
                LARGE_INTEGER due{};
                due.QuadPart = -40000LL; // 4 ms (250 Hz)
                if (SetWaitableTimerEx(timer, &due, 0, nullptr, nullptr, nullptr, 0)) {
                    WaitForSingleObjectEx(timer, 10, FALSE);
                } else {
                    std::this_thread::sleep_for(std::chrono::milliseconds(4));
                }
            } else {
                std::this_thread::sleep_for(std::chrono::milliseconds(4));
            }
        }
        quietAll();
        if (timer) CloseHandle(timer);
    }

    void suspend() {
        xjar::logNote("APP suspending");
        SuspendingDeferral deferral{nullptr};
        {
            std::lock_guard guard(suspendLock_);
            std::swap(deferral, suspend_);
        }
        keyboard_.hide();
        stopInputThread();
        releaseExtendedExecution();
        xjar::raiseThreadPriority(0);
        matchDisplay(0, 0, false);
        displayMode_ = {};
        hdrSignal_ = false;
        streaming_ = false;
        hadOverlayMeshes_ = false;
        chordSinceUs_ = 0;
        chordFired_ = false;
        chordWasDown_ = false;
        altTabSinceUs_ = 0;
        altTabFired_ = false;
        altTabWasDown_ = false;
        prevWantGame_ = false;
        lastChordProgress_ = 0.0f;
        appSuspended_ = true;
        uiSounds_.suspend();
        if (engine_) xjar_suspend(engine_);
        if (renderer_) renderer_->trim();
        try {
            if (deferral) deferral.Complete();
        } catch (const hresult_error&) {
            xjar::logNote("APP suspend deferral expired");
        }
    }

    void resumeFromSuspend() {
        if (!appSuspended_) return;
        xjar::logNote("APP resuming");
        appSuspended_ = false;
        uiSounds_.resume();
        refreshDisplayInfo(displayInfo_);
        displayInfo_.supports_vrr = renderer_->tearingSupported();
        const auto size = clampedDisplaySize(displayInfo_);
        renderer_->resize(size.width, size.height);
        renderer_->notifyDisplayChanged();
        nextDisplayCheck_ = 0;
        clockRefreshAt_ = 0;
        if (engine_) {
            xjar_set_display(engine_, &displayInfo_);
            xjar_resume(engine_);
            startInputThread();
        } else {
            startEngine();
        }
    }

    std::unique_ptr<Renderer> renderer_;
    std::unique_ptr<VideoDecoder> decoder_;
    AudioOutput audio_;
    UiSounds uiSounds_;
    NativeKeyboard keyboard_;
    XjarEngine* engine_ = nullptr;
    ExtendedExecutionSession extended_{nullptr};
    std::thread inputThread_;
    HANDLE inputWake_ = nullptr;
    std::atomic_bool stopInput_{false}, windowActive_{true}, inBackground_{false}, leavingBackground_{false};
    std::atomic_bool inputVibration_{true};
    std::atomic_int inputDeadzone_{8};
    std::mutex gateLock_;
    PadGate gate_;
    std::mutex rumbleLock_;
    std::array<RumbleState, 4> rumbles_{};
    std::mutex modeLock_;
    std::tuple<int, int, bool> requestedDisplay_{};
    std::mutex suspendLock_;
    SuspendingDeferral suspend_{nullptr};
    std::atomic_bool suspending_{false}, resumed_{false};
    std::atomic_bool uiPadsDirty_{true}, inputPadsDirty_{true};
    CoreWindow window_{nullptr};
    std::uint64_t failingSince_ = 0, rebuiltAt_ = 0, nextDisplayCheck_ = 0, settleUntil_ = 0, drawnAt_ = 0;
    std::uint64_t chordSinceUs_ = 0, altTabSinceUs_ = 0, clockRefreshAt_ = 0;
    std::array<Gamepad, 4> uiPads_{nullptr, nullptr, nullptr, nullptr};
    winrt::event_token padAddedToken_{};
    winrt::event_token padRemovedToken_{};
    winrt::event_token audioDeviceToken_{};
    bool padEventsRegistered_ = false;
    std::string clockText_;
    float lastChordProgress_ = 0.0f;
    unsigned rebuilds_ = 0;
    XjarDisplayInfo displayInfo_{};
    UiPadNavigator uiNav_;
    bool closed_ = false, streaming_ = false, hdrSignal_ = false, appSuspended_ = false;
    bool chordWasDown_ = false, chordFired_ = false, hadOverlayMeshes_ = false;
    bool altTabWasDown_ = false, altTabFired_ = false, prevWantGame_ = false;
    std::tuple<int, int, bool> displayMode_{};
};

// Log only relative addresses inside XJAR.exe so crash reports map against XJAR.map.
extern "C" IMAGE_DOS_HEADER __ImageBase;
LONG WINAPI onCrash(EXCEPTION_POINTERS* info) {
    if (!info || !info->ExceptionRecord) return EXCEPTION_CONTINUE_SEARCH;
    const auto* record = info->ExceptionRecord;
    const auto base = reinterpret_cast<std::uintptr_t>(&__ImageBase);
    const auto* headers = reinterpret_cast<const IMAGE_NT_HEADERS*>(base + __ImageBase.e_lfanew);
    const auto offset = reinterpret_cast<std::uintptr_t>(record->ExceptionAddress) - base;
    char note[160];
    std::snprintf(note, sizeof(note), "exception 0x%08lx XJAR offset=0x%llx thread=%lu phase=%s",
        static_cast<unsigned long>(record->ExceptionCode),
        static_cast<unsigned long long>(offset < headers->OptionalHeader.SizeOfImage ? offset : 0),
        GetCurrentThreadId(), xjar::phase);
    xjar::fatalNote(note);
    return EXCEPTION_CONTINUE_SEARCH;
}
} // namespace

int __stdcall wWinMain(HINSTANCE, HINSTANCE, PWSTR, int) {
    init_apartment();
    xjar::setPaths(
        to_string(Windows::Storage::ApplicationData::Current().LocalFolder().Path()),
        to_string(Package::Current().InstalledLocation().Path()));
    xjar::openLog("xjar.log");

    const auto version = Package::Current().Id().Version();
    char note[80];
    std::snprintf(note, sizeof(note), "APP XJAR Play start %u.%u.%u.%u",
        version.Major, version.Minor, version.Build, version.Revision);
    xjar::logNote(note);

    SetUnhandledExceptionFilter(onCrash);
    std::set_terminate([] {
        char line[128];
        std::snprintf(line, sizeof(line), "terminate thread=%lu phase=%s",
            GetCurrentThreadId(), xjar::phase);
        xjar::fatalNote(line);
        std::abort();
    });

    try {
        CoreApplication::Run(make<View>());
    } catch (const hresult_error& e) {
        char text[256];
        std::snprintf(text, sizeof(text), "hr=0x%08x %s",
            static_cast<unsigned>(e.code().value), to_string(e.message()).c_str());
        xjar::fatalNote(text);
        return 1;
    } catch (const std::exception& e) {
        xjar::fatalNote(e.what());
        return 1;
    }
    xjar::logNote("APP exit");
    return 0;
}
