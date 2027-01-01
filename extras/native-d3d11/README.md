# VectorPanel native Direct3D 11 preview

This Windows example lets an application developer opt into the VectorPanel overlay. The demo links to VectorPanelD3D11.lib. Windows loads VectorPanelD3D11.dll at process startup and the host draws the overlay at the end of each frame. The DLL uses Direct3D 11.1 and Dear ImGui. It runs independently of the GPU vendor. Use a matching build of the desktop app and DLL. Previous preview renderers use a different connection and cannot participate.

## Try the demo

1. Start VectorPanel and enable **Settings → General → Enable native in-game rendering** and **Open overlay with Alt+Z**.
2. Under **Per-game overlay**, browse to the **VectorPanelDemo.exe** you plan to run. Select **In-game only**, confirm support for this demo and click **Save choice**. Each architecture has a separate path.
3. Keep VectorPanel running and open **VectorPanelDemo.exe** from the desired architecture folder. Keep its matching DLL in the same folder. The demo displays animated blue bars in a window. It never changes your display mode.
4. With the demo focused, press **Alt+Z** to open and close the menu. **Alt+6** toggles performance metrics while the menu is open. **Esc** ends the demo. If no menu appears, check Alt+Z registration and the connection message in General settings.

The demo uses the desktop app’s real shortcut handling. Review your capture settings before using any capture control. Screenshots, recording and replay use your selected window or entire display and enabled audio sources. Running either program alone does not start a capture.

## Integrate with your own application

Use the DLL and import library matching the host's architecture. Include the supplied VectorPanelD3D11.h, link VectorPanelD3D11.lib and ship VectorPanelD3D11.dll with the host in your normal installation directory. The import is a required dependency of that executable. A missing DLL or architecture mismatch prevents it from starting. Do not place the DLL in unrelated game or system directories.

- Call `VP_Create(device)` on the host render thread after creating the device. On failure, skip the overlay and continue rendering.
- Call `VP_DrawLive(instance, target, width, height)` on the same thread after drawing the scene and before presenting it. Supply the current SDR color target and dimensions in pixels. No game window or source is selected for capture by this call.
- Call `VP_Destroy(instance)` before releasing that device. Recreate the instance after device replacement. The renderer saves and restores the host's immediate context state and retains no back buffer between frames.
- Use one render thread for the DLL and one active game surface. This preview targets SDR. It does not implement a Direct3D 12 renderer.

The UI is drawn only when VectorPanel recognizes the approved foreground process and publishes a recent frame. The protocol carries text and display flags. The game signals presence and reads the shared frame. VP_DrawLive also signals successful menu submission. Inputs and capture decisions stay in VectorPanel. The optional VP_Draw entry point accepts a host-supplied frame and does not signal the desktop app.

## Build and verify

From a VectorPanel source checkout, use CMake 3.24 or newer and Visual Studio with the C++ desktop workload. CMake fetches the pinned Dear ImGui archive, verifies its hash and builds the Host Grotesk font texture offline from the repository assets.

```powershell
cmake -S extras/native-d3d11 -B target/native-d3d11/x64 -A x64
cmake --build target/native-d3d11/x64 --config Release
ctest --test-dir target/native-d3d11/x64 -C Release -V
```

Replace both occurrences of x64 in the first command and the output directories in the other two commands with Win32 for x86. The test executable verifies startup loading before device creation, drawing at two sizes, invalid and stale frames, and restoration of render targets and viewports. Run native_host_test.exe with --preview to save its synthetic frame to preview.bmp in the current directory. No desktop pixels are read.

After building both architectures, run `cargo test --locked --bin vector-panel game_overlay::tests::native_bridge_roundtrip -- --ignored --exact` from the source root. It uses an isolated local rule list and simulated focus, draws the Rust menu data to an offscreen D3D11 texture in each test host and checks the menu pixels and acknowledgement. It never opens a game or records the desktop.

Run `tools/package-native.ps1` from the repository root to build and test both architectures and package the DLLs, libraries, headers, demo and license files. For an optional DXGI fullscreen test, see `tools/fullscreen-test/README.md` in the source checkout.

See [Microsoft’s import library documentation](https://learn.microsoft.com/en-us/windows/win32/dlls/dynamic-link-library-creation) for Windows startup behavior. Distribute LICENSE and THIRD_PARTY.md with the compiled demo and DLL.
