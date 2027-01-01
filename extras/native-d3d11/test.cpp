// A cooperating host imports VectorPanel at link time and supplies its own
// render targets. The test never opens a window or reads desktop pixels.
#include <d3d11.h>
#include "VectorPanelD3D11.h"
#include "draw.hpp"
#include <wrl/client.h>
#include <cstdio>
#include <cstring>
#include <fstream>
#include <limits>
#include <memory>
#include <stdexcept>
#include <string_view>
#include <thread>
#include <utility>
#include <vector>

namespace {
using Microsoft::WRL::ComPtr;
using Pixels = std::vector<uint32_t>;
using Renderer = std::unique_ptr<void, decltype(&VP_Destroy)>;

// Keep checks active under Release builds.
#define REQUIRE(test) do { if (!(test)) throw std::runtime_error(#test); } while (0)

struct Target {
    ComPtr<ID3D11Texture2D> image;
    ComPtr<ID3D11RenderTargetView> view;
    ComPtr<ID3D11Texture2D> staging;

    Target(ID3D11Device* device, UINT w, UINT h) {
        D3D11_TEXTURE2D_DESC d = {w, h, 1, 1, DXGI_FORMAT_B8G8R8A8_UNORM, {1, 0},
            D3D11_USAGE_DEFAULT, D3D11_BIND_RENDER_TARGET, 0, 0};
        REQUIRE(SUCCEEDED(device->CreateTexture2D(&d, nullptr, &image)));
        REQUIRE(SUCCEEDED(device->CreateRenderTargetView(image.Get(), nullptr, &view)));
        d.Usage = D3D11_USAGE_STAGING;
        d.BindFlags = 0;
        d.CPUAccessFlags = D3D11_CPU_ACCESS_READ;
        REQUIRE(SUCCEEDED(device->CreateTexture2D(&d, nullptr, &staging)));
    }

    Pixels read(ID3D11DeviceContext* ctx) const {
        D3D11_TEXTURE2D_DESC d;
        image->GetDesc(&d);
        Pixels data(size_t(d.Width) * d.Height);
        ctx->CopyResource(staging.Get(), image.Get());
        D3D11_MAPPED_SUBRESOURCE map;
        REQUIRE(SUCCEEDED(ctx->Map(staging.Get(), 0, D3D11_MAP_READ, 0, &map)));
        for (UINT y = 0; y < d.Height; ++y)
            std::memcpy(data.data() + y * d.Width,
                static_cast<const BYTE*>(map.pData) + y * map.RowPitch, d.Width * 4);
        ctx->Unmap(staging.Get(), 0);
        return data;
    }
};

void save_preview(const Pixels& data, UINT w, UINT h) {
    // The source texture already holds tightly packed BGRA after row readback.
    BITMAPINFOHEADER info{};
    info.biSize = sizeof(info);
    info.biWidth = static_cast<LONG>(w);
    info.biHeight = -static_cast<LONG>(h);
    info.biPlanes = 1;
    info.biBitCount = 32;
    info.biSizeImage = w * h * 4;
    BITMAPFILEHEADER file{};
    file.bfType = 0x4d42;
    file.bfOffBits = sizeof(file) + sizeof(info);
    file.bfSize = file.bfOffBits + info.biSizeImage;
    std::ofstream out("preview.bmp", std::ios::binary);
    out.write(reinterpret_cast<const char*>(&file), sizeof(file));
    out.write(reinterpret_cast<const char*>(&info), sizeof(info));
    out.write(reinterpret_cast<const char*>(data.data()), info.biSizeImage);
    out.close();
    REQUIRE(out);
}

vp::Frame sample() {
    vp::Frame f{};
    f.magic = 0x31504756;
    f.size = sizeof(f);
    f.pid = GetCurrentProcessId();
    f.flags = vp::Menu | vp::Hud | vp::Indicator | vp::Recording | vp::Right | vp::Bottom;
    strcpy_s(f.menu_hint, "Alt+Z");
    strcpy_s(f.indicator, "Recording   03:42   Mic muted");
    strcpy_s(f.hud[0], "FPS   120");
    strcpy_s(f.hud[1], "GPU usage   67%");
    strcpy_s(f.hud[2], "Temperature   58 C");
    const char* labels[] = {"Screenshot", "Stop recording", "Start instant replay",
        "Save replay", "Microphone", "Performance HUD"};
    const char* details[] = {"Selected game window", "Finish and save video", "Stop recording first",
        "Start instant replay first", "Mic muted", "On"};
    for (int i = 0; i < 6; ++i) {
        sprintf_s(f.rows[i].key, "Alt+%d", i + 1);
        strcpy_s(f.rows[i].label, labels[i]);
        strcpy_s(f.rows[i].detail, details[i]);
    }
    f.tick_ms = GetTickCount64();
    return f;
}

void check_frame() {
    auto f = sample();
    f.tick_ms = 100;
    REQUIRE(vp::valid(f, f.pid, 1600));
    REQUIRE(!vp::valid(f, f.pid, 1601));
    REQUIRE(!vp::valid(f, f.pid, 99));
    REQUIRE(!vp::valid(f, f.pid + 1, 100));
    --f.size;
    REQUIRE(!vp::valid(f, f.pid, 100));
    ++f.size;
    ++f.magic;
    REQUIRE(!vp::valid(f, f.pid, 100));
    --f.magic;
    f.flags = 256;
    REQUIRE(!vp::valid(f, f.pid, 100));
    f.flags = 255;
    strcpy_s(f.toast, "UTF-8 \xc3\xa9");
    REQUIRE(vp::valid(f, f.pid, 100));
    strcpy_s(f.toast, "UTF-8 \xc3");
    REQUIRE(!vp::valid(f, f.pid, 100));
    strcpy_s(f.toast, "line\nbreak");
    REQUIRE(!vp::valid(f, f.pid, 100));
    f.toast[0] = 0;
    std::memset(f.rows[5].detail, 'x', sizeof(f.rows[5].detail));
    REQUIRE(!vp::valid(f, f.pid, 100));
}

// Draw to an independent CPU-side ImGui context so every vertex can be
// checked before GPU clipping. The texture IDs here are never dereferenced.
bool draw_lists(const vp::Frame& frame, ImVec2 size, ImTextureID atlas, float fps,
                vp::Reader* reader = nullptr) {
    auto& io = ImGui::GetIO();
    io.DisplaySize = size;
    ImGui::NewFrame();
    io.Framerate = fps;
    const bool queued = vp::draw(frame, atlas) == vp::MenuDraw::Queued;
    if (queued && reader) reader->confirm_menu();
    ImGui::Render();
    REQUIRE(queued == (size.x >= 320 && size.y >= 200 && (frame.flags & vp::Menu)));
    const auto data = ImGui::GetDrawData();
    for (auto* list : data->CmdLists)
        for (const auto& vertex : list->VtxBuffer)
            REQUIRE(vertex.pos.x >= 0 && vertex.pos.x <= size.x &&
                    vertex.pos.y >= 0 && vertex.pos.y <= size.y);
    return data->TotalVtxCount > 0;
}

void check_reader() {
    vp::Reader reader;
    vp::Frame out{};
    REQUIRE(!reader.sample(false, out));
    const vp::Handle hidden(OpenEventW(SYNCHRONIZE, FALSE, vp::Name(L"MenuDrawn").text));
    REQUIRE(!hidden.value);
    REQUIRE(!reader.sample(true, out));
    const vp::Handle pulse(OpenEventW(SYNCHRONIZE, FALSE, vp::Name(L"Pulse").text));
    const vp::Handle drawn(OpenEventW(SYNCHRONIZE, FALSE, vp::Name(L"MenuDrawn").text));
    REQUIRE(WaitForSingleObject(pulse.value, 0) == WAIT_OBJECT_0);
    REQUIRE(WaitForSingleObject(pulse.value, 0) == WAIT_TIMEOUT);
    REQUIRE(WaitForSingleObject(drawn.value, 0) == WAIT_TIMEOUT);
    {
        const vp::Handle mutex(CreateMutexW(nullptr, TRUE, vp::Name(L"Lock").text));
        REQUIRE(mutex.value && GetLastError() != ERROR_ALREADY_EXISTS);
        const vp::Handle mapping(CreateFileMappingW(INVALID_HANDLE_VALUE, nullptr,
            PAGE_READWRITE, 0, sizeof(out), vp::Name(L"Frame").text));
        REQUIRE(mapping.value && GetLastError() != ERROR_ALREADY_EXISTS);
        const auto view = MapViewOfFile(mapping.value, FILE_MAP_WRITE, 0, 0, sizeof(out));
        REQUIRE(view);
        auto f = sample();
        f.flags = vp::Menu;
        std::memcpy(view, &f, sizeof(f));
        REQUIRE(UnmapViewOfFile(view));
        vp::Read result = vp::Read::Empty;
        std::thread other([&] { result = vp::snapshot(out); });
        other.join();
        REQUIRE(result == vp::Read::Contended);
        REQUIRE(ReleaseMutex(mutex.value));
        REQUIRE(!reader.sample(false, out));
        REQUIRE(reader.sample(true, out));
        REQUIRE(std::memcmp(&f, &out, sizeof(out)) == 0);
        REQUIRE(WaitForSingleObject(drawn.value, 0) == WAIT_TIMEOUT);

        // A tiny surface skips the menu. Each usable draw signals once.
        REQUIRE(!draw_lists(out, {128, 128}, 0, 120, &reader));
        REQUIRE(WaitForSingleObject(drawn.value, 0) == WAIT_TIMEOUT);
        for (int i = 0; i < 2; ++i) {
            REQUIRE(draw_lists(out, {800, 600}, 1, 120, &reader));
            REQUIRE(WaitForSingleObject(drawn.value, 0) == WAIT_OBJECT_0);
            REQUIRE(WaitForSingleObject(drawn.value, 0) == WAIT_TIMEOUT);
        }
    }
    REQUIRE(!reader.sample(false, out));
    REQUIRE(!reader.sample(true, out)); // The disconnected publisher left no cached menu.
}

void check_geometry() {
    REQUIRE(vp::font::Text(1, "Temp 58 °C", 16));
    REQUIRE(!vp::font::Text(1, "á", 16));
    REQUIRE(!vp::font::Text(0, "Screenshot", 16));
    ImGui::CreateContext();
    auto& io = ImGui::GetIO();
    io.IniFilename = io.LogFilename = nullptr;
    io.Fonts->AddFontDefaultVector();
    REQUIRE(io.Fonts->Build());
    check_reader();
    auto f = sample();
    strcpy_s(f.toast, "Screenshot saved");
    f.rows[5].key[0] = 0;
    for (int i = 0; i < 8; ++i) sprintf_s(f.hud[i], "Metric %d  123.4", i);
    for (const auto size : {ImVec2(640, 480), ImVec2(1280, 720), ImVec2(3840, 2160)}) {
        for (f.flags = 0; f.flags < 256; ++f.flags) {
            const bool visible = (f.flags & (vp::Menu | vp::Hud | vp::Indicator | vp::Toast)) != 0;
            REQUIRE(draw_lists(f, size, 0, 120) == visible);
            REQUIRE(draw_lists(f, size, 2, 120) == visible);
        }
    }
    f = {};
    f.flags = vp::Hud | vp::RenderFps;
    REQUIRE(draw_lists(f, {1920, 1080}, 0, 120));
    REQUIRE(!draw_lists(f, {1920, 1080}, 0, std::numeric_limits<float>::quiet_NaN()));
    REQUIRE(!draw_lists(f, {1920, 1080}, 0, 0));
    ImGui::DestroyContext();
}

// Paired with the Rust bridge test. Only foreground selection is synthetic.
// The named events, read-only frame, renderer and GPU readback are real.
void exercise_bridge(ID3D11Device* device, ID3D11DeviceContext* ctx) {
    Renderer renderer(VP_Create(device), &VP_Destroy);
    REQUIRE(renderer);
    Target target(device, 800, 600);
    vp::Reader reader;
    bool submitted = false;
    for (auto deadline = GetTickCount64() + 8000; GetTickCount64() < deadline; Sleep(10)) {
        vp::Frame frame{};
        if (!reader.sample(true, frame)) continue;
        if (!(frame.flags & vp::Menu)) {
            if (submitted) return; // Rust saw the draw feedback and closed the menu.
            continue;
        }
        if (submitted) continue;
        REQUIRE(std::strcmp(frame.rows[0].label, "Bridge test") == 0);
        constexpr float bg[] = {0, 0, 0, 1};
        ctx->ClearRenderTargetView(target.view.Get(), bg);
        REQUIRE(VP_Draw(renderer.get(), target.view.Get(), 800, 600, &frame));
        unsigned green = 0;
        for (const auto pixel : target.read(ctx))
            green += (pixel & 0xffffffu) == 0x76b900u;
        REQUIRE(green >= 20);
        reader.confirm_menu();
        submitted = true;
    }
    throw std::runtime_error("Timed out waiting for the Rust overlay test");
}

void exercise(ID3D11Device* device, ID3D11DeviceContext* ctx, bool preview) {
    // A different bound target and viewport expose state leaks to the host.
    Target previous(device, 16, 16);
    const D3D11_VIEWPORT viewport = {1, 2, 12, 13, 0, 1};
    ctx->OMSetRenderTargets(1, previous.view.GetAddressOf(), nullptr);
    ctx->RSSetViewports(1, &viewport);
    auto check_state = [&] {
        ComPtr<ID3D11RenderTargetView> restored;
        ctx->OMGetRenderTargets(1, &restored, nullptr);
        REQUIRE(restored.Get() == previous.view.Get());
        D3D11_VIEWPORT actual{};
        UINT count = 1;
        ctx->RSGetViewports(&count, &actual);
        REQUIRE(count == 1 && actual.TopLeftX == viewport.TopLeftX
            && actual.TopLeftY == viewport.TopLeftY && actual.Width == viewport.Width
            && actual.Height == viewport.Height && actual.MinDepth == viewport.MinDepth
            && actual.MaxDepth == viewport.MaxDepth);
    };

    Renderer renderer(VP_Create(device), &VP_Destroy);
    REQUIRE(renderer);
    // Synthetic snapshots are independent of a live desktop menu session.
    // Even if another reader in this process advertises menu feedback, these
    // offscreen submissions must not signal its event.
    vp::Reader reader;
    vp::Frame unused;
    REQUIRE(!reader.sample(true, unused));
    const vp::Handle drawn(OpenEventW(SYNCHRONIZE, FALSE, vp::Name(L"MenuDrawn").text));
    REQUIRE(WaitForSingleObject(drawn.value, 0) == WAIT_TIMEOUT);
    for (const auto& [w, h] : {std::pair{1280u, 720u}, std::pair{800u, 600u}}) {
        Target target(device, w, h);
        constexpr float bg[] = {0.10f, 0.145f, 0.20f, 1.0f};
        ctx->ClearRenderTargetView(target.view.Get(), bg);
        const auto original = target.read(ctx);
        auto draw = [&](const vp::Frame& frame, BOOL expected) {
            REQUIRE(VP_Draw(renderer.get(), target.view.Get(), w, h, &frame) == expected);
            check_state();
            return target.read(ctx);
        };
        auto hidden = sample();
        hidden.flags = 0;
        REQUIRE(draw(hidden, TRUE) == original);
        auto request = sample();
        REQUIRE(!VP_Draw(renderer.get(), nullptr, w, h, &request));
        REQUIRE(!VP_Draw(renderer.get(), target.view.Get(), 20, 20, &request));
        REQUIRE(!VP_DrawLive(renderer.get(), nullptr, w, h));
        auto stale = sample();
        stale.tick_ms -= 2000;
        REQUIRE(draw(stale, FALSE) == original);
        auto malformed = sample();
        std::memset(malformed.rows[0].label, 'A', sizeof(malformed.rows[0].label));
        REQUIRE(draw(malformed, FALSE) == original);
        auto visible = draw(sample(), TRUE);
        REQUIRE(WaitForSingleObject(drawn.value, 0) == WAIT_TIMEOUT);
        // A HUD by itself cannot pass the menu check or vice versa.
        UINT menu = 0, hud = 0, record = 0;
        for (UINT y = 0; y < h; ++y) {
            for (UINT x = 0; x < w; ++x) {
                const auto rgb = visible[y * w + x] & 0xffffffu;
                if (x < w / 2 && rgb == 0x76b900u) ++menu;
                if (x >= w / 2 && y >= h / 2 && rgb == 0x76b900u) ++hud;
                if (x >= w / 2 && y < h / 2 && rgb == 0xff5852u) ++record;
            }
        }
        REQUIRE(menu >= 20);
        REQUIRE(hud >= 20);
        REQUIRE(record >= 10);
        REQUIRE(visible.back() == original.back());
        printf("%ux%u passed, menu=%u HUD=%u recording=%u pixels\n", w, h, menu, hud, record);
        if (preview && w == 1280) save_preview(visible, w, h);
    }
    renderer.reset();
    check_state();
    // Creating another renderer on the same device must work after cleanup.
    renderer.reset(VP_Create(device));
    REQUIRE(renderer);
    renderer.reset();
    check_state();
    ctx->ClearState();
}
} // namespace

int main(int argc, char** argv) try {
    REQUIRE(GetModuleHandleW(L"VectorPanelD3D11.dll"));
    puts("VectorPanelD3D11.dll loaded before D3D11 device creation");
    bool warp = false, preview = false, bridge = false;
    for (int i = 1; i < argc; ++i) {
        const std::string_view option(argv[i]);
        if (option == "--warp") warp = true;
        else if (option == "--preview") preview = true;
        else if (option == "--bridge") bridge = true;
        else throw std::runtime_error("Expected --warp, --bridge or --preview");
    }
    ComPtr<ID3D11Device> device;
    ComPtr<ID3D11DeviceContext> ctx;
    const auto type = warp ? D3D_DRIVER_TYPE_WARP : D3D_DRIVER_TYPE_HARDWARE;
    const HRESULT hr = D3D11CreateDevice(nullptr, type, nullptr, D3D11_CREATE_DEVICE_BGRA_SUPPORT,
        nullptr, 0, D3D11_SDK_VERSION, &device, nullptr, &ctx);
    if (!warp && hr == DXGI_ERROR_UNSUPPORTED) {
        puts("Hardware D3D11 device unavailable");
        return 77;
    }
    REQUIRE(SUCCEEDED(hr));
    puts(warp ? "D3D11 WARP" : "D3D11 hardware");
    if (bridge) exercise_bridge(device.Get(), ctx.Get());
    else {
        check_frame();
        check_geometry();
        exercise(device.Get(), ctx.Get(), preview);
    }
    return 0;
} catch (const std::exception& e) {
    fprintf(stderr, "Test failed: %s\n", e.what());
    return 1;
}
