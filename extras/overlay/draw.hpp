#pragma once

#include "frame.hpp"
#include "font.hpp"
#include <imgui.h>
#include <algorithm>
#include <cmath>

namespace vp {
constexpr ImU32 accent = IM_COL32(118, 185, 0, 255);
constexpr ImU32 green = IM_COL32(157, 221, 54, 255);
constexpr ImU32 white = IM_COL32(247, 249, 250, 255);
constexpr ImU32 muted = IM_COL32(181, 187, 193, 255);
constexpr ImU32 ink = IM_COL32(18, 20, 22, 243);
constexpr ImU32 tile = IM_COL32(38, 41, 44, 245);
constexpr ImU32 line = IM_COL32(98, 105, 112, 120);

// Use only the host's foreground draw list. No interactive windows, overlay
// toggle, mouse cursor or changes to the host's fonts are needed.
struct Canvas {
    ImDrawList *list;
    float scale;
    ImTextureID atlas;

    ImVec2 at(float x, float y) const { return { x * scale, y * scale }; }

    float width(const char *s, float size) const {
        if (const font::Text run{atlas, s, size * scale})
            return std::ceil(run.pixels() / scale);
        return std::ceil(ImGui::CalcTextSize(s).x * size / ImGui::GetFontSize());
    }

    void rect(float x, float y, float w, float h, ImU32 color, float radius) const {
        list->AddRectFilled(at(x, y), at(x + w, y + h), color, radius * scale);
    }

    void panel(float x, float y, float w, float h) const {
        rect(x, y + 4, w, h, IM_COL32(0, 0, 0, 75), 14);
        rect(x, y, w, h, ink, 14);
        list->AddRect(at(x, y), at(x + w, y + h), line, 14 * scale, scale);
    }

    void text(const char *s, float x, float y, float w, float size, ImU32 color) const {
        if (!s[0]) return;
        const ImVec4 clip(x * scale, y * scale, (x + w) * scale, (y + size + 4) * scale);
        const float px = size * scale;
        if (const font::Text run{atlas, s, px})
            return run.draw(list, atlas, clip, px, color);
        // Bound every field to its own rectangle, even with oversized host
        // fonts or unusually long bindings. Strings are always literal text.
        list->AddText(ImGui::GetFont(), px, at(x, y), color, s, nullptr, 0, &clip);
    }

    void menu(float y, const Frame &f) const {
        constexpr float x = 24, w = 410;
        panel(x, y, w, 466);

        // Same two overlapping faces as the desktop app mark.
        const float cx = x + 36, cy = y + 34;
        list->AddQuadFilled(at(cx + 5, cy + 12), at(cx - 5, cy + 12),
            at(cx - 17, cy - 12), at(cx - 7, cy - 12), IM_COL32(79, 128, 0, 255));
        list->AddQuadFilled(at(cx - 5, cy + 12), at(cx + 7, cy - 12),
            at(cx + 17, cy - 12), at(cx + 5, cy + 12), accent);
        text("VectorPanel", x + 62, y + 22, 172, 24, white);
        if (f.menu_hint[0]) {
            const float key = std::clamp(width(f.menu_hint, 15) + 26, 74.f, 113.f);
            text("Close", x + w - key - 69, y + 26, 48, 15, muted);
            rect(x + w - key - 16, y + 19, key, 30, tile, 8);
            text(f.menu_hint, x + w - key - 4, y + 26, key - 16, 15, white);
        }

        y += 67;
        for (const Row &row : f.rows) {
            const bool enabled = row.key[0] != 0;
            const float key = std::clamp(width(row.key, 16) + 28, 85.f, 132.f);
            const float left = x + w - key - 26;
            rect(x + 12, y, w - 24, 58, tile, 9);
            text(row.label, x + 27, y + (row.detail[0] ? 8 : 19), left - x - 37, 18,
                enabled ? white : muted);
            text(row.detail, x + 27, y + 32, left - x - 37, 15, muted);
            if (enabled) {
                rect(left, y + 13, key, 32, IM_COL32(49, 70, 27, 255), 8);
                const float inset = std::max(8.f, (key - width(row.key, 16)) * .5f);
                text(row.key, left + inset, y + 21, key - inset - 6, 16, green);
            }
            y += 64;
        }
    }
};

// Only menu geometry counts toward menu feedback. The host may already
// have queued unrelated widgets on the same draw list.
enum class MenuDraw { Skipped, Queued };

inline MenuDraw draw(const Frame &f, ImTextureID atlas = 0) {
    if (!(f.flags & (Menu | Hud | Indicator | Toast))) return MenuDraw::Skipped;
    const auto &io = ImGui::GetIO();
    const auto display = io.DisplaySize;
    if (!(display.x >= 320 && display.y >= 200)) return MenuDraw::Skipped;
    // Reserve separate columns for quick actions and notifications. Even on
    // small displays there is room for all nine readings and the full menu.
    const float scale = std::min({ display.y / 780, display.x / 920,
        std::clamp(display.y / 1080, 1.f, 2.5f) });
    const float w = display.x / scale, h = display.y / scale;
    const Canvas c{ImGui::GetForegroundDrawList(), scale, atlas};

    float hud_h = 0;
    const bool left = !(f.flags & Right), top = !(f.flags & Bottom);
    if (f.flags & Hud) {
        char fps[40];
        const char *lines[9];
        int count = 0;
        if ((f.flags & RenderFps) && std::isfinite(io.Framerate) && io.Framerate > 0) {
            std::snprintf(fps, sizeof(fps), "Render FPS  %.1f", io.Framerate);
            lines[count++] = fps;
        }
        for (const auto &line : f.hud)
            if (line[0]) lines[count++] = line;
        if (count) {
            float width = 174;
            for (int i = 0; i < count; ++i)
                width = std::max(width, std::min(c.width(lines[i], 17) + 46, 418.f));
            hud_h = 24.f + count * 23.f;
            const float x = left ? 24 : w - width - 24;
            const float y = top ? 24 : h - hud_h - 24;
            c.panel(x, y, width, hud_h);
            c.rect(x + 12, y + 14, 3, hud_h - 28, accent, 1);
            for (int i = 0; i < count; ++i)
                c.text(lines[i], x + 26, y + 14 + i * 23, width - 36, 17, white);
        }
    }

    const float room = hud_h > 0 ? hud_h + 16 : 0;
    auto menu = MenuDraw::Skipped;
    if (f.flags & Menu) {
        const int before = c.list->IdxBuffer.Size;
        c.menu(24 + (left && top ? room : 0), f);
        if (c.list->IdxBuffer.Size > before) menu = MenuDraw::Queued;
    }

    if ((f.flags & Indicator) && f.indicator[0]) {
        const float width = std::min(c.width(f.indicator, 17) + 62, 420.f);
        const float x = w - width - 24, y = 24 + (!left && top ? room : 0);
        c.panel(x, y, width, 44);
        c.list->AddCircleFilled(c.at(x + 22, y + 22), scale * 6,
            f.flags & Recording ? IM_COL32(255, 88, 82, 255) : green);
        c.text(f.indicator, x + 39, y + 13, width - 49, 17, white);
    }

    if ((f.flags & Toast) && f.toast[0]) {
        const float available = w - (f.flags & Menu ? 482 : 48);
        const float width = std::min({ c.width(f.toast, 17) + 52, 720.f, available });
        const float x = w - width - 24, y = h - 72 - (!top ? room : 0);
        c.panel(x, y, width, 48);
        c.rect(x + 14, y + 12, 3, 24, accent, 1);
        c.text(f.toast, x + 30, y + 15, width - 40, 17, white);
    }
    return menu;
}
} // namespace vp
