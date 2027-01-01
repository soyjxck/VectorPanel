// Private Direct3D 11 smoke test. Never capture a desktop, another process
// or a different swap chain. Only our own synthetic frame reaches disk.
#include <windows.h>
#include <d3d11.h>
#include <wrl/client.h>
#include <shellapi.h>
#include "VectorPanelD3D11.h"
#include "frame.hpp"
#include <algorithm>
#include <cstdio>
#include <memory>
#include <new>
#include <string_view>

using Microsoft::WRL::ComPtr;
namespace {
FILE *report;
HWND window;
bool closing, exclusive, quick, interactive, clicked, synthetic, headless;
ULONGLONG capture_after;
constexpr float navy[] = { 0.035f, 0.055f, 0.078f, 1.f };
using Renderer = std::unique_ptr<void, decltype(&VP_Destroy)>;

bool check(const char *name, HRESULT hr) {
    fprintf(report, "%s=0x%08lX\n", name, static_cast<unsigned long>(hr));
    return hr == S_OK;
}

LRESULT CALLBACK process(HWND hwnd, UINT msg, WPARAM wp, LPARAM lp) {
    if (msg == WM_LBUTTONUP) clicked = true;
    if (msg == WM_PAINT && interactive && !capture_after) {
        PAINTSTRUCT paint;
        HDC dc = BeginPaint(hwnd, &paint);
        RECT area;
        GetClientRect(hwnd, &area);
        FillRect(dc, &area, GetSysColorBrush(COLOR_WINDOW));
        DrawTextW(dc, synthetic ? L"Click here to start the VectorPanel test." :
            L"Click here to start the VectorPanel test. When the screen turns blue, press Alt+Z once.",
            -1, &area, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
        EndPaint(hwnd, &paint);
        return 0;
    }
    if (msg == WM_CLOSE || (msg == WM_KEYDOWN && wp == VK_ESCAPE)) {
        closing = true;
        return 0; // Leave fullscreen before destroying the window.
    }
    return DefWindowProcW(hwnd, msg, wp, lp);
}

bool pump() {
    MSG msg;
    while (PeekMessageW(&msg, nullptr, 0, 0, PM_REMOVE)) {
        if (msg.message == WM_QUIT) return false;
        TranslateMessage(&msg);
        DispatchMessageW(&msg);
    }
    return !closing;
}

bool save_bmp(UINT width, UINT height, BYTE *rgba) {
    const DWORD bytes = width * height * 4;
    // The menu's green V starts at 55 logical pixels from the left.
    // Ignore the thin green stripes in notifications and the performance HUD.
    const float scale = std::min({ height / 780.f, width / 920.f,
        std::clamp(height / 1080.f, 1.f, 2.5f) });
    unsigned green = 0;
    for (DWORD i = 0; i < bytes; i += 4) {
        if (rgba[i] == 118 && rgba[i + 1] == 185 && rgba[i + 2] == 0) {
            const float x = static_cast<float>(i / 4 % width) / scale;
            if (x >= 50 && x <= 80) ++green;
        }
        std::swap(rgba[i], rgba[i + 2]);
        rgba[i + 3] = 255;
    }
    BITMAPFILEHEADER file = {};
    BITMAPINFOHEADER info = {};
    file.bfType = 0x4d42;
    file.bfOffBits = sizeof file + sizeof info;
    file.bfSize = file.bfOffBits + bytes;
    info.biSize = sizeof info;
    info.biWidth = static_cast<LONG>(width);
    info.biHeight = -static_cast<LONG>(height); // top down
    info.biPlanes = 1;
    info.biBitCount = 32;
    info.biSizeImage = bytes;
    FILE *out = nullptr;
    const char *filename = headless ? "headless.bmp" : exclusive ? "exclusive.bmp" : "windowed.bmp";
    if (fopen_s(&out, filename, "wb") != 0) {
        fprintf(report, "BMP open failed\n");
        return false;
    }
    const bool saved = fwrite(&file, sizeof file, 1, out) == 1
        && fwrite(&info, sizeof info, 1, out) == 1 && fwrite(rgba, bytes, 1, out) == 1;
    const bool ok = fclose(out) == 0 && saved;
    fprintf(report, "bmp=%d width=%u height=%u accent_pixels=%u\n", ok, width, height, green);
    return ok && green >= 20;
}

// The source is the probe's render target, copied before flip-discard Present.
bool read_back(ID3D11Device *device, ID3D11DeviceContext *context, ID3D11Texture2D *buffer) {
    D3D11_TEXTURE2D_DESC desc;
    buffer->GetDesc(&desc);
    if (desc.Format != DXGI_FORMAT_R8G8B8A8_UNORM || !desc.Width || !desc.Height ||
        desc.Width > 8192 || desc.Height > 8192 || desc.SampleDesc.Count != 1) {
        fprintf(report, "Unsupported probe texture\n");
        return false;
    }
    desc.Usage = D3D11_USAGE_STAGING;
    desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ;
    desc.BindFlags = desc.MiscFlags = 0;
    ComPtr<ID3D11Texture2D> staging;
    if (!check("Create staging texture", device->CreateTexture2D(&desc, nullptr, &staging)))
        return false;
    const UINT stride = desc.Width * 4;
    std::unique_ptr<BYTE[]> rgba(new(std::nothrow) BYTE[stride * desc.Height]);
    if (!rgba) return false;
    context->CopyResource(staging.Get(), buffer);
    D3D11_MAPPED_SUBRESOURCE map;
    if (!check("Map staging texture", context->Map(staging.Get(), 0, D3D11_MAP_READ, 0, &map)))
        return false;
    for (UINT row = 0; row < desc.Height; ++row)
        std::memcpy(rgba.get() + row * stride, static_cast<BYTE*>(map.pData) + row * map.RowPitch, stride);
    context->Unmap(staging.Get(), 0);
    return save_bmp(desc.Width, desc.Height, rgba.get());
}

bool draw(void *renderer, ID3D11RenderTargetView *target, UINT width, UINT height) {
    if (!synthetic) return VP_DrawLive(renderer, target, width, height) != FALSE;
    vp::Frame frame{};
    frame.magic = 0x31504756;
    frame.size = sizeof(frame);
    frame.pid = GetCurrentProcessId();
    frame.flags = vp::Menu;
    constexpr const char *actions[] = {"Screenshot", "Record", "Instant replay",
        "Save replay", "Microphone", "Performance HUD"};
    for (int i = 0; i < 6; ++i) {
        sprintf_s(frame.rows[i].key, "Alt+%d", i + 1);
        strcpy_s(frame.rows[i].label, actions[i]);
        strcpy_s(frame.rows[i].detail, "Test display only");
    }
    frame.tick_ms = GetTickCount64();
    return VP_Draw(renderer, target, width, height, &frame) != FALSE;
}

bool offscreen() {
    ComPtr<ID3D11Device> device;
    ComPtr<ID3D11DeviceContext> context;
    if (!check("Create WARP device", D3D11CreateDevice(nullptr, D3D_DRIVER_TYPE_WARP, nullptr,
        0, nullptr, 0, D3D11_SDK_VERSION, &device, nullptr, &context))) return false;
    Renderer renderer(VP_Create(device.Get()), VP_Destroy);
    D3D11_TEXTURE2D_DESC desc = {1280, 720, 1, 1, DXGI_FORMAT_R8G8B8A8_UNORM, {1, 0},
        D3D11_USAGE_DEFAULT, D3D11_BIND_RENDER_TARGET, 0, 0};
    ComPtr<ID3D11Texture2D> buffer;
    ComPtr<ID3D11RenderTargetView> target;
    if (!renderer ||
        !check("Create texture", device->CreateTexture2D(&desc, nullptr, &buffer)) ||
        !check("Create target", device->CreateRenderTargetView(buffer.Get(), nullptr, &target))) return false;
    context->ClearRenderTargetView(target.Get(), navy);
    return draw(renderer.get(), target.Get(), desc.Width, desc.Height)
        && read_back(device.Get(), context.Get(), buffer.Get());
}

bool state(IDXGISwapChain *chain, bool expected, const char *label) {
    BOOL active = FALSE;
    if (!check("GetFullscreenState", chain->GetFullscreenState(&active, nullptr))) return false;
    fprintf(report, "%s fullscreen=%d foreground=%d\n", label, active, GetForegroundWindow() == window);
    return (active != FALSE) == expected;
}

bool render(ID3D11Device *device, ID3D11DeviceContext *context, IDXGISwapChain *chain,
            ULONGLONG deadline) {
    if (exclusive) {
        if (!pump() || GetForegroundWindow() != window) {
            fprintf(report, "No foreground focus. Skipping fullscreen.\n");
            return false;
        }
        if (!check("SetFullscreenState(TRUE)", chain->SetFullscreenState(TRUE, nullptr))) return false;
        if (!check("ResizeBuffers", chain->ResizeBuffers(0, 0, 0, DXGI_FORMAT_UNKNOWN, 0))) return false;
    }
    if (!state(chain, exclusive, "start")) return false;
    ComPtr<ID3D11Texture2D> buffer;
    ComPtr<ID3D11RenderTargetView> target;
    if (!check("GetBuffer", chain->GetBuffer(0, IID_PPV_ARGS(&buffer)))
        || !check("CreateRenderTargetView", device->CreateRenderTargetView(buffer.Get(), nullptr, &target)))
        return false;
    D3D11_TEXTURE2D_DESC desc;
    buffer->GetDesc(&desc);
    fprintf(report, "buffer=%ux%u format=%u\n", desc.Width, desc.Height, static_cast<unsigned>(desc.Format));
    if (desc.Format != DXGI_FORMAT_R8G8B8A8_UNORM) return false;

    Renderer renderer(VP_Create(device), VP_Destroy);
    if (!renderer) {
        fprintf(report, "VP_Create failed\n");
        return false;
    }
    // Give a live user time to open the menu and leave time for cleanup.
    capture_after = std::min(GetTickCount64() + (quick ? 730 : 5400), deadline - 900);
    unsigned presents = 0;
    while (GetTickCount64() < deadline && pump()) {
        if (GetForegroundWindow() != window) {
            fprintf(report, "Focus lost. Ending test.\n");
            return false;
        }
        context->ClearRenderTargetView(target.Get(), navy);
        if (!draw(renderer.get(), target.Get(), desc.Width, desc.Height)) {
            fprintf(report, "Native draw failed\n");
            return false;
        }
        const bool capture = GetTickCount64() >= capture_after;
        const bool verified = capture && read_back(device, context, buffer.Get());
        const HRESULT hr = chain->Present(1, 0);
        if (hr != S_OK) return check("Present", hr);
        ++presents;
        if (capture) {
            fprintf(report, "presents=%u verified=%d\n", presents, verified);
            return state(chain, exclusive, "end") && verified && GetForegroundWindow() == window;
        }
    }
    return false;
}

bool run(ULONGLONG deadline) {
    ComPtr<IDXGIFactory1> factory;
    ComPtr<IDXGIAdapter1> adapter;
    ComPtr<ID3D11Device> device;
    ComPtr<ID3D11DeviceContext> context;
    if (!check("CreateDXGIFactory1", CreateDXGIFactory1(IID_PPV_ARGS(&factory)))
        || !check("EnumAdapters1", factory->EnumAdapters1(0, &adapter))
        || !check("D3D11CreateDevice", D3D11CreateDevice(adapter.Get(), D3D_DRIVER_TYPE_UNKNOWN,
            nullptr, 0, nullptr, 0, D3D11_SDK_VERSION, &device, nullptr, &context)))
        return false;
    DXGI_SWAP_CHAIN_DESC desc = {};
    desc.BufferDesc.Format = DXGI_FORMAT_R8G8B8A8_UNORM;
    desc.SampleDesc.Count = 1;
    desc.BufferUsage = DXGI_USAGE_RENDER_TARGET_OUTPUT;
    desc.BufferCount = 2;
    desc.OutputWindow = window;
    desc.Windowed = TRUE;
    desc.SwapEffect = DXGI_SWAP_EFFECT_FLIP_DISCARD;
    // No ALLOW_MODE_SWITCH flag, custom refresh rate or ResizeTarget.
    ComPtr<IDXGISwapChain> chain;
    if (!check("CreateSwapChain", factory->CreateSwapChain(device.Get(), &desc, &chain))
        || !check("MakeWindowAssociation", factory->MakeWindowAssociation(window, DXGI_MWA_NO_ALT_ENTER)))
        return false;
    if (GetTickCount64() >= deadline - 900) {
        fprintf(report, "Initialization timeout.\n");
        return false;
    }
    // render releases all back-buffer references on every return path.
    const bool result = render(device.Get(), context.Get(), chain.Get(), deadline);
    if (exclusive) {
        context->ClearState();
        context->Flush();
        const bool reset = check("SetFullscreenState(FALSE)", chain->SetFullscreenState(FALSE, nullptr));
        if (!state(chain.Get(), false, "restored") || !reset) return false;
    }
    return result;
}

bool options() {
    int count;
    auto args = CommandLineToArgvW(GetCommandLineW(), &count);
    if (!args) return false;
    bool valid = true;
    for (int i = 1; i < count; ++i) {
        const std::wstring_view flag(args[i]);
        if (flag == L"--headless") headless = synthetic = true;
        else if (flag == L"--synthetic") synthetic = true;
        else if (flag == L"--exclusive") exclusive = true;
        else if (flag == L"--quick") quick = true;
        else if (flag == L"--interactive") interactive = true;
        else valid = false;
    }
    LocalFree(args);
    return valid && (!headless || count == 2) && !(interactive && quick);
}
} // namespace

int WINAPI wWinMain(HINSTANCE instance, HINSTANCE, PWSTR, int) {
    if (!options()) return 2;
    const char *filename = headless ? "headless.log" : exclusive ? "exclusive.log" : "windowed.log";
    if (fopen_s(&report, filename, "w") != 0) return 3;
    setvbuf(report, nullptr, _IONBF, 0);
    fprintf(report, "source=%s bits=%u\n", synthetic ? "VP_Draw" : "VP_DrawLive",
        static_cast<unsigned>(sizeof(void*) * 8));
    if (headless) {
        const bool result = offscreen();
        fprintf(report, "result=%s\n", result ? "pass" : "fail");
        fclose(report);
        return result ? 0 : 1;
    }
    SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    const int screen_w = GetSystemMetrics(SM_CXSCREEN), screen_h = GetSystemMetrics(SM_CYSCREEN);
    fprintf(report, "pid=%lu requested=%d desktop=%dx%d\n", GetCurrentProcessId(), exclusive, screen_w, screen_h);
    WNDCLASSW cls = {};
    cls.lpfnWndProc = process;
    cls.hInstance = instance;
    cls.lpszClassName = L"VectorPanelD3D11Probe";
    cls.hCursor = LoadCursorW(nullptr, IDC_ARROW);
    if (!RegisterClassW(&cls)) {
        fprintf(report, "RegisterClass failed=%lu\n", GetLastError());
        return 4;
    }
    const int w = exclusive && !interactive ? screen_w : std::min(1280, screen_w);
    const int h = exclusive && !interactive ? screen_h : std::min(720, screen_h);
    window = CreateWindowExW(0, cls.lpszClassName, L"VectorPanel D3D11 probe", WS_POPUP,
        (screen_w - w) / 2, (screen_h - h) / 2, w, h, nullptr, nullptr, instance, nullptr);
    if (!window) {
        fprintf(report, "CreateWindow failed=%lu\n", GetLastError());
        return 5;
    }
    ShowWindow(window, SW_SHOWNORMAL);
    // Give Windows a short activation interval. Never request fullscreen if
    // the application is still in the background.
    const ULONGLONG activation = GetTickCount64() + (interactive ? 30000 : 1700);
    while ((GetForegroundWindow() != window || (interactive && !clicked)) && pump() && GetTickCount64() < activation)
        Sleep(10);
    const bool focused = GetForegroundWindow() == window && (!interactive || clicked);
    if (!focused) fprintf(report, "The test window did not receive focus.\n");
    const bool result = focused && pump() && run(GetTickCount64() + 7000);
    DestroyWindow(window);
    window = nullptr;
    fprintf(report, "result=%s\n", result ? "pass" : "fail");
    fclose(report);
    return result ? 0 : 1;
}
