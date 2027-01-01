// A cooperating host. The import library supplies the overlay at startup.
// Only this window's synthetic scene is drawn. VectorPanel owns its hotkeys.
#include <windows.h>
#include <d3d11_1.h>
#include <wrl/client.h>
#include <cmath>
#include <memory>
#include "VectorPanelD3D11.h"

namespace {
using Microsoft::WRL::ComPtr;
constexpr UINT width = 1100, height = 680;
constexpr auto title = L"VectorPanel Direct3D 11 demo  |  Alt+Z for overlay  |  Esc to exit";

LRESULT CALLBACK window_proc(HWND window, UINT message, WPARAM key, LPARAM data) {
    if (message == WM_CLOSE || message == WM_DESTROY ||
        (message == WM_KEYDOWN && key == VK_ESCAPE)) {
        PostQuitMessage(0);
        return 0;
    }
    return DefWindowProcW(window, message, key, data);
}

// Moving bars make it easy to see that rendering continues beneath the HUD.
void scene(ID3D11DeviceContext1* context, ID3D11RenderTargetView* target, double t, bool clear_views) {
    const float sky[] = {0.035f, 0.075f, 0.13f + 0.02f * static_cast<float>(std::sin(t)), 1.f};
    constexpr float blue[] = {0.065f, 0.24f, 0.36f, 1.f};
    context->ClearRenderTargetView(target, sky);
    if (!clear_views) return;
    D3D11_RECT bars[44];
    for (LONG i = 0; i < 44; ++i) {
        const double wave = 70 * std::sin(t + i * .23) + 35 * std::sin(1.7 * t - i * .46);
        bars[i] = {25 * i + 2, 470 + static_cast<LONG>(wave), 25 * i + 23, height};
    }
    context->ClearView(target, blue, bars, ARRAYSIZE(bars));
}

bool run(HWND window, int show) {
    DXGI_SWAP_CHAIN_DESC desc{};
    desc.BufferDesc.Width = width;
    desc.BufferDesc.Height = height;
    desc.BufferDesc.Format = DXGI_FORMAT_R8G8B8A8_UNORM;
    desc.SampleDesc.Count = 1;
    desc.BufferUsage = DXGI_USAGE_RENDER_TARGET_OUTPUT;
    desc.BufferCount = 2;
    desc.OutputWindow = window;
    desc.Windowed = TRUE;
    desc.SwapEffect = DXGI_SWAP_EFFECT_FLIP_DISCARD;
    ComPtr<ID3D11Device> device;
    ComPtr<IDXGISwapChain> chain;
    ComPtr<ID3D11DeviceContext> immediate;
    if (FAILED(D3D11CreateDeviceAndSwapChain(nullptr, D3D_DRIVER_TYPE_HARDWARE, nullptr,
            0, nullptr, 0, D3D11_SDK_VERSION, &desc, &chain, &device, nullptr, &immediate)))
        return false;

    ComPtr<IDXGIFactory> factory;
    ComPtr<ID3D11DeviceContext1> context;
    ComPtr<ID3D11Texture2D> buffer;
    ComPtr<ID3D11RenderTargetView> target;
    if (FAILED(chain->GetParent(IID_PPV_ARGS(&factory))) ||
        FAILED(factory->MakeWindowAssociation(window, DXGI_MWA_NO_ALT_ENTER)) ||
        FAILED(immediate.As(&context)) ||
        FAILED(chain->GetBuffer(0, IID_PPV_ARGS(&buffer))) ||
        FAILED(device->CreateRenderTargetView(buffer.Get(), nullptr, &target)))
        return false;

    std::unique_ptr<void, decltype(&VP_Destroy)> overlay(VP_Create(device.Get()), VP_Destroy);
    if (!overlay) return false;
    D3D11_FEATURE_DATA_D3D11_OPTIONS options{};
    const bool clear_views = SUCCEEDED(device->CheckFeatureSupport(
        D3D11_FEATURE_D3D11_OPTIONS, &options, sizeof(options))) && options.ClearView;
    ShowWindow(window, show);
    const auto start = GetTickCount64();
    for (;;) {
        MSG msg;
        while (PeekMessageW(&msg, nullptr, 0, 0, PM_REMOVE)) {
            if (msg.message == WM_QUIT) return true;
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        if (IsIconic(window) || !IsWindowVisible(window)) {
            WaitMessage();
            continue;
        }
        scene(context.Get(), target.Get(), (GetTickCount64() - start) * .001, clear_views);
        VP_DrawLive(overlay.get(), target.Get(), width, height);
        const HRESULT result = chain->Present(1, 0);
        if (FAILED(result)) return false;
        if (result == DXGI_STATUS_OCCLUDED || GetForegroundWindow() != window)
            MsgWaitForMultipleObjectsEx(0, nullptr, 100, QS_ALLINPUT, MWMO_INPUTAVAILABLE);
    }
}
} // namespace

int WINAPI wWinMain(HINSTANCE instance, HINSTANCE, PWSTR, int show) {
    WNDCLASSW cls{};
    cls.hInstance = instance;
    cls.lpfnWndProc = window_proc;
    cls.hCursor = LoadCursorW(nullptr, IDC_ARROW);
    cls.lpszClassName = L"VectorPanelD3D11Demo";
    if (!RegisterClassW(&cls)) return 1;
    constexpr DWORD style = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX;
    RECT rect{0, 0, width, height};
    if (!AdjustWindowRect(&rect, style, FALSE)) return 1;
    HWND window = CreateWindowW(cls.lpszClassName, title, style, CW_USEDEFAULT, CW_USEDEFAULT,
        rect.right - rect.left, rect.bottom - rect.top, nullptr, nullptr, instance, nullptr);
    if (!window) return 1;
    const bool ok = run(window, show);
    if (!ok) MessageBoxW(window, L"Direct3D or the overlay could not render the demo.",
        L"VectorPanel Direct3D 11 demo", MB_OK | MB_ICONERROR);
    DestroyWindow(window);
    return ok ? 0 : 1;
}
