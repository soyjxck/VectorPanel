#pragma once
#include <d3d11.h>

namespace vp { struct Frame; }

#ifdef VP_BUILD_D3D11
#define VP_API extern "C" __declspec(dllexport)
#else
#define VP_API extern "C" __declspec(dllimport)
#endif

// Call from the host's render thread. One instance per device. The host owns
// the render target and calls DrawLive after its scene, before presentation.
VP_API void* WINAPI VP_Create(ID3D11Device* device) noexcept;
VP_API BOOL WINAPI VP_DrawLive(void* instance, ID3D11RenderTargetView* target,
    UINT width, UINT height) noexcept;
VP_API void WINAPI VP_Destroy(void* instance) noexcept;

// Optional, for a host supplying its own fixed-layout snapshot (see frame.hpp).
VP_API BOOL WINAPI VP_Draw(void* instance, ID3D11RenderTargetView* target,
    UINT width, UINT height, const vp::Frame* frame) noexcept;
#undef VP_API
