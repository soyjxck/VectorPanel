#pragma once
#include <cstdint>

namespace vp::font {
constexpr int width = 512, height = 256;
constexpr int sizes[] = {17, 34};
constexpr wchar_t symbols[] = L"\u00b0\u00b7\u00d7\u2013\u2014";
constexpr int count = 95 + (sizeof(symbols) / sizeof(wchar_t) - 1);

struct Glyph {
    uint16_t x, y, w, h;
    int16_t dx, dy;
    uint16_t advance64;
};
} // namespace vp::font
