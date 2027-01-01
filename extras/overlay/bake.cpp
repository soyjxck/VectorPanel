// Build tool only. The native renderer never reads font files in the game.
#define STB_TRUETYPE_IMPLEMENTATION
#include <imstb_truetype.h>
#include "atlas.hpp"
#include <fstream>
#include <vector>

int wmain(int argc, wchar_t **argv) {
    using namespace vp::font;
    if (argc != 3) return 1;
    std::ifstream input(argv[1], std::ios::binary);
    std::vector<unsigned char> data((std::istreambuf_iterator<char>(input)), {});
    stbtt_fontinfo info{};
    if (data.empty() || !stbtt_InitFont(&info, data.data(), 0)) return 2;

    int codes[count];
    for (int i = 0; i < count; ++i) {
        codes[i] = i < 95 ? 32 + i : symbols[i - 95];
        if (!stbtt_FindGlyphIndex(&info, codes[i])) return 3;
    }
    stbtt_pack_range ranges[2]{};
    stbtt_packedchar glyphs[2][count];
    for (int i = 0; i < 2; ++i) {
        ranges[i].font_size = STBTT_POINT_SIZE(sizes[i]);
        ranges[i].array_of_unicode_codepoints = codes;
        ranges[i].num_chars = count;
        ranges[i].chardata_for_range = glyphs[i];
    }
    std::vector<unsigned char> pixels(width * height);
    stbtt_pack_context pack;
    if (!stbtt_PackBegin(&pack, pixels.data(), width, height, 0, 2, nullptr)) return 4;
    const int ok = stbtt_PackFontRanges(&pack, data.data(), 0, ranges, 2);
    stbtt_PackEnd(&pack);
    if (!ok) return 5;

    std::ofstream out(argv[2], std::ios::binary);
    out << "namespace vp::font {\ninline constexpr Glyph glyphs[2][count] = {\n";
    for (auto &face : glyphs) {
        out << "{\n";
        for (const auto &g : face)
            out << "{" << g.x0 << ',' << g.y0 << ',' << g.x1 - g.x0 << ',' << g.y1 - g.y0
                << ',' << int(g.xoff) << ',' << int(g.yoff) << ',' << int(g.xadvance * 64 + .5f) << "},\n";
        out << "},\n";
    }
    out << "};\ninline constexpr unsigned char alpha[height * width] = {\n";
    for (int i = 0; i < width * height; ++i) {
        out << int(pixels[i]) << ',';
        if (i % 64 == 63) out << '\n';
    }
    out << "};\n}\n";
    return out.flush() ? 0 : 6;
}
