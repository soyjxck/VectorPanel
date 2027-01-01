# VectorPanel native Direct3D 11 probe

This test program links VectorPanelD3D11 directly. Windows loads the matching DLL when the probe starts. The probe clears its own render target, draws the overlay and copies one frame from that target before presentation. It never reads another window or the desktop.

## Build

From a PowerShell prompt in the repository root, with CMake 3.24 or newer and Visual Studio C++ desktop tools installed, run

```powershell
.\tools\fullscreen-test\build.ps1
.\tools\fullscreen-test\build.ps1 -X86
```

The builds use separate directories under `target/native-fullscreen`. The first command builds `x64/Release` and the second builds `Win32/Release`. Keep `VectorPanelProbe.exe` and its matching `VectorPanelD3D11.dll` together in this location. CMake downloads the pinned Dear ImGui sources. To use an existing copy of that same revision, supply `-ImGuiSource <directory>` to the build script.

## Offscreen check

```powershell
ctest --test-dir target/native-fullscreen/x64 -C Release -R native-probe-offscreen --output-on-failure
ctest --test-dir target/native-fullscreen/Win32 -C Release -R native-probe-offscreen --output-on-failure
```

These tests pass `--headless` alone. This draws a synthetic menu with `VP_Draw` into a 1280 × 720 WARP texture without opening a window. See `headless.log` and `headless.bmp` in each build directory. This checks the linked renderer and pixel readback. It does not exercise the desktop app, shortcuts or fullscreen transitions.

## Live menu check

1. In VectorPanel, enable **Settings → General → Open overlay with Alt+Z** and **Enable native in-game rendering**. Under **Per-game overlay**, select the exact probe executable you built and save **In-game only**.
2. Open PowerShell in that executable’s `Release` directory. Run `.\VectorPanelProbe.exe --interactive`, click the test window and press Alt+Z once the scene turns blue. Leave the menu open. Press Escape to end the test early.
3. Check `windowed.log` for `source=VP_DrawLive` and `result=pass`. Inspect `windowed.bmp` to confirm the actual menu.
4. Only when ready for a temporary display transition, repeat with `.\VectorPanelProbe.exe --interactive --exclusive`. Check `exclusive.log` and `exclusive.bmp`. The host requests DXGI fullscreen and restores windowed mode before exiting. It does not request a refresh rate or resolution change.

The default is windowed. Without `--interactive`, the probe expects to receive focus at launch. With `--interactive`, it waits up to 30 seconds for a click. It stops on focus loss and exits after readback or a seven-second render deadline. Use `--quick` in place of `--interactive` for readback after about 730 ms. Add `--synthetic` to a windowed or exclusive run to test rendering without the desktop app. That mode uses fixed menu data with no active shortcuts.

The log identifies the source and process architecture. A live pass requires the requested DXGI state at the start and end, a successful presentation, a saved bitmap with at least 20 green menu-mark pixels, and successful restoration after an exclusive run. A previous bitmap may remain after a failed run. DXGI state and a buffer readback cannot prove final presentation on a physical monitor.
