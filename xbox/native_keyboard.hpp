// SPDX-License-Identifier: GPL-3.0-only
// Native Xbox OS virtual keyboard integration via CoreTextEditContext + InputPane.
#pragma once
#include <string>
#include <winrt/Windows.UI.Core.h>
#include <winrt/Windows.UI.Text.Core.h>
#include <winrt/Windows.UI.ViewManagement.h>

class NativeKeyboard {
public:
    struct Event {
        bool changed = false;
        bool submitted = false;
        bool cancelled = false;
        std::string deltaText;
        std::string fullText;
    };

    void attach(winrt::Windows::UI::Core::CoreWindow const& window);
    void setLogicalScreenSize(float logicalW, float logicalH) noexcept {
        logicalW_ = logicalW > 1.0f ? logicalW : 1920.0f;
        logicalH_ = logicalH > 1.0f ? logicalH : 1080.0f;
    }
    void show(const std::string& initialUtf8, float boxX, float boxY, float boxW, float boxH);
    void hide();
    bool visible() const noexcept { return visible_; }
    Event poll();

private:
    winrt::Windows::UI::Core::CoreWindow window_{nullptr};
    winrt::Windows::UI::Text::Core::CoreTextEditContext context_{nullptr};
    winrt::Windows::UI::ViewManagement::InputPane pane_{nullptr};
    std::wstring text_;
    std::wstring appended_;
    int caret_ = 0;
    float logicalW_ = 1920.0f;
    float logicalH_ = 1080.0f;
    float boxX_ = 128.0f, boxY_ = 132.0f, boxW_ = 1664.0f, boxH_ = 58.0f;
    bool visible_ = false;
    bool changed_ = false;
    bool submitted_ = false;
    bool cancelled_ = false;
};
