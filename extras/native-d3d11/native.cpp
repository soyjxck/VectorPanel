// Explicitly linked by a cooperating host. Graphics work starts only when the
// host supplies a device. No initialization or rendering in the DLL loader.
#include "VectorPanelD3D11.h"
#include <d3d11_1.h>
#include <wrl/client.h>
#include <imgui.h>
#include <backends/imgui_impl_dx11.h>
#include <chrono>
#include <memory>
#include <vector>
#include "draw.hpp"

namespace {
using Microsoft::WRL::ComPtr;
using Clock = std::chrono::steady_clock;

struct BindUI {
    ImGuiContext* saved;
    explicit BindUI(ImGuiContext* current) : saved(ImGui::GetCurrentContext()) {
        ImGui::SetCurrentContext(current);
    }
    ~BindUI() { ImGui::SetCurrentContext(saved); }
};

// All GPU state used for drawing belongs to this plugin. In particular,
// neither keep a reference to the host back buffer nor change its bindings.
struct BindGPU {
    ID3D11DeviceContext1* context;
    ComPtr<ID3DDeviceContextState> previous;
    BindGPU(ID3D11DeviceContext1* ctx, ID3DDeviceContextState* local) : context(ctx) {
        context->SwapDeviceContextState(local, &previous);
    }
    ~BindGPU() {
        context->ClearState();
        context->SwapDeviceContextState(previous.Get(), nullptr);
    }
};

struct Overlay {
    vp::Reader reader;
    ComPtr<ID3D11Device1> device;
    ComPtr<ID3D11DeviceContext1> context;
    ComPtr<ID3DDeviceContextState> state;
    ComPtr<ID3D11ShaderResourceView> atlas;
    ImGuiContext* ui = nullptr;
    bool initialized = false;
    Clock::time_point last = Clock::now();

    ~Overlay() {
        if (!ui) return;
        BindUI current(ui);
        if (initialized) ImGui_ImplDX11_Shutdown();
        ImGui::DestroyContext(ui);
    }

    bool create(ID3D11Device* d) {
        if (!d || FAILED(d->QueryInterface(IID_PPV_ARGS(&device)))) return false;
        device->GetImmediateContext1(&context);
        const auto level = device->GetFeatureLevel();
        const UINT flags = d->GetCreationFlags() & D3D11_CREATE_DEVICE_SINGLETHREADED;
        if (FAILED(device->CreateDeviceContextState(flags, &level, 1, D3D11_SDK_VERSION,
                   __uuidof(ID3D11Device), nullptr, &state))) return false;

        BindUI current(nullptr);
        ui = ImGui::CreateContext();
        if (!ui) return false;
        auto& io = ImGui::GetIO();
        io.IniFilename = io.LogFilename = nullptr;
        io.Fonts->AddFontDefaultVector();
        initialized = ImGui_ImplDX11_Init(device.Get(), context.Get());
        if (!initialized || !ImGui_ImplDX11_CreateDeviceObjects()) return false;

        using namespace vp::font;
        std::vector<uint32_t> pixels(width * height);
        for (size_t i = 0; i < pixels.size(); ++i)
            pixels[i] = 0xffffffu | (uint32_t(alpha[i]) << 24);
        D3D11_TEXTURE2D_DESC desc = {width, height, 1, 1, DXGI_FORMAT_R8G8B8A8_UNORM,
            {1,0}, D3D11_USAGE_IMMUTABLE, D3D11_BIND_SHADER_RESOURCE, 0, 0};
        D3D11_SUBRESOURCE_DATA data = {pixels.data(), width * 4, 0};
        ComPtr<ID3D11Texture2D> texture;
        return SUCCEEDED(device->CreateTexture2D(&desc, &data, &texture)) &&
               SUCCEEDED(device->CreateShaderResourceView(texture.Get(), nullptr, &atlas));
    }

    bool draw(ID3D11RenderTargetView* target, UINT w, UINT h, const vp::Frame& frame) {
        if (!vp::valid(frame, GetCurrentProcessId(), GetTickCount64())) return false;
        if (!(frame.flags & (vp::Menu|vp::Hud|vp::Indicator|vp::Toast))) {
            last = Clock::now();
            return true;
        }
        if (!target || w<320 || h<200 || w>16384 || h>16384) return false;
        ComPtr<ID3D11Device> owner;
        target->GetDevice(&owner);
        if (owner.Get() != static_cast<ID3D11Device*>(device.Get())) return false;

        BindGPU gpu(context.Get(), state.Get());
        BindUI current(ui);
        auto& io = ImGui::GetIO();
        const auto now = Clock::now();
        io.DisplaySize = ImVec2(float(w), float(h));
        // A long gap is time without drawing. It must not skew the Render FPS.
        io.DeltaTime = std::min(0.25f,
            std::max(0.000001f, std::chrono::duration<float>(now-last).count()));
        last = now;
        ImGui_ImplDX11_NewFrame();
        ImGui::NewFrame();
        const auto menu = vp::draw(frame, reinterpret_cast<ImTextureID>(atlas.Get()));
        ImGui::Render();
        auto* data = ImGui::GetDrawData();
        if ((frame.flags & vp::Menu) && (menu != vp::MenuDraw::Queued || !data->TotalIdxCount))
            return false;
        context->OMSetRenderTargets(1, &target, nullptr);
        ImGui_ImplDX11_RenderDrawData(data);
        return SUCCEEDED(device->GetDeviceRemovedReason());
    }
};
}

void* WINAPI VP_Create(ID3D11Device* d) noexcept {
    try {
        auto instance = std::make_unique<Overlay>();
        return instance->create(d) ? instance.release() : nullptr;
    } catch (...) { return nullptr; }
}

BOOL WINAPI VP_Draw(void* instance,
    ID3D11RenderTargetView* target, UINT width, UINT height, const vp::Frame* frame) noexcept {
    try {
        return instance && frame && static_cast<Overlay*>(instance)->draw(target, width, height, *frame);
    } catch (...) { return FALSE; }
}

BOOL WINAPI VP_DrawLive(void* instance, ID3D11RenderTargetView* target,
    UINT width, UINT height) noexcept {
    if (!instance || !target) return FALSE;
    DWORD pid = 0;
    HWND window = GetForegroundWindow();
    if (window) GetWindowThreadProcessId(window, &pid);
    vp::Frame frame;
    auto* overlay = static_cast<Overlay*>(instance);
    if (!overlay->reader.sample(pid == GetCurrentProcessId(), frame)) {
        overlay->last = Clock::now();
        return TRUE;
    }
    const BOOL submitted = VP_Draw(instance, target, width, height, &frame);
    if (submitted && (frame.flags & vp::Menu)) overlay->reader.confirm_menu();
    return submitted;
}

void WINAPI VP_Destroy(void* instance) noexcept {
    delete static_cast<Overlay*>(instance);
}
