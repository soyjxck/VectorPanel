#pragma once
#include <Windows.h>
#include <imgui.h>
#include <cmath>
#include <cwchar>
#include "atlas.hpp"
#include "atlas.inc"

namespace vp::font {
// Use one face for an entire string. Anything outside the small built-in
// glyph set falls back to the active ImGui font and text renderer.
class Text {
    wchar_t indices[256];
    int count_ = 0;
    int face;
    float ratio;
    unsigned advance = 0;

public:
    Text(ImTextureID atlas, const char *s, float px) : face(px > 24), ratio(px / sizes[face]) {
        if (!atlas) return;
        const int length = MultiByteToWideChar(CP_UTF8, MB_ERR_INVALID_CHARS, s, -1, indices, 256);
        if (!length) return;
        for (int i = 0; i < length - 1; ++i) {
            auto &ch = indices[i];
            if (ch >= 32 && ch < 127) {
                ch -= 32;
            } else {
                const auto symbol = std::wcschr(symbols, ch);
                if (!symbol) return;
                ch = static_cast<wchar_t>(95 + (symbol - symbols));
            }
            advance += glyphs[face][ch].advance64;
        }
        count_ = length - 1;
    }

    explicit operator bool() const { return count_ != 0; }
    float pixels() const { return advance * ratio / 64; }

    void draw(ImDrawList *list, ImTextureID texture, ImVec4 clip, float px, ImU32 color) const {
        const float y = std::round(clip.y + px * .85f);
        float x = clip.x;
        list->PushClipRect({clip.x, clip.y}, {clip.z, clip.w}, true);
        list->PushTexture(texture);
        for (int i = 0; i < count_; ++i) {
            const auto &g = glyphs[face][indices[i]];
            if (g.w && g.h) {
                const float l = std::round(x + g.dx * ratio);
                const float t = std::round(y + g.dy * ratio);
                list->AddImage(texture, {l, t}, {l + g.w * ratio, t + g.h * ratio},
                    {float(g.x) / width, float(g.y) / height},
                    {float(g.x + g.w) / width, float(g.y + g.h) / height}, color);
            }
            x += g.advance64 * ratio / 64;
        }
        list->PopTexture();
        list->PopClipRect();
    }
};
} // namespace vp::font
