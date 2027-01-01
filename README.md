# VectorPanel

A native Rust desktop app for managing GeForce drivers, graphics profiles and display modes on Windows 10 and 11 x64. VectorPanel is an independent, open source project. It uses NVIDIA's installed driver and requires no NVIDIA App, login or permanent background service.

## Running VectorPanel

Extract the portable archive and open `vector-panel.exe`. Start as a regular user. NVIDIA's installer can request elevation. Certain driver profiles also require administrator rights to save. The app verifies project signatures on update archives. The executable has no Windows Authenticode certificate, so Windows may show an unknown publisher.

### Updates

Select **Updates** at the bottom of the sidebar to check VectorPanel and the NVIDIA driver together or separately. Each has its own switch for automatic checks. Both are on by default and check at startup and every 24 hours while the app is open. A green dot marks available updates. Downloads and installations always start with your click.

- **VectorPanel** checks stable [GitHub releases](https://github.com/soyjxck/VectorPanel/releases). While the repository is private, install [GitHub CLI](https://cli.github.com/) in its default Program Files location and sign in with an account that has read access. The app uses the CLI's existing sign-in. It also supports public releases without the CLI.
- **Download update** checks the Windows x64 ZIP against GitHub's size and SHA-256 digest. Starting in 0.7.0, VectorPanel also requires a matching `.zip.sig` from the same release. It verifies the entire ZIP with its built-in public key before extraction and checks the executable version before installation. Keep all five files from the portable ZIP together in a writable folder and run as a standard user.
- Choose **Update and restart** when ready. Save or discard any pending profile edits and finish display previews or active game display changes first. VectorPanel replaces only its packaged files and reopens on **Updates** so you can confirm the installed version. Local settings and backups stay in your user profile.
- **View drivers** opens the Drivers page, where you can choose the release channel, download the package and start NVIDIA's installer.

### Settings

Open **Settings** in the sidebar for app preferences. Changes save as you make them. Use **3D settings** to edit NVIDIA profiles.

- **General** lets you select Light or Dark. The header on the other pages uses the same theme preference. Closing the window sends VectorPanel to the system tray by default. Minimizing keeps it on the taskbar unless you enable **Minimize to the system tray**. Click the tray icon or launch the same copy again to reopen it. Right-click the icon for Updates, Settings or Exit. **Exit VectorPanel** in Settings also quits the app.
- **Windows startup** is off by default. Enable **Launch VectorPanel at sign-in** to create a shortcut in your Windows Startup folder. Optionally enable **Start in the tray at sign-in**. Turn off sign-in launch before moving or removing the portable folder. The shortcut points to this copy of VectorPanel.
- **Updates & notifications** controls the two daily checks, the Game Ready or Studio driver channel and Windows notifications for new versions and completed or failed downloads. Use **Send test** to try a notification. Windows notification preferences can silence these alerts. Select an update alert to review it in VectorPanel.
- **Downloads** shows the driver download folder, tracked installer count and size. Choose a different local folder or restore the default for future downloads. **Clear downloads** asks you to review the list first. It removes only unchanged installers tracked in the selected folder since version 0.8. Existing drivers, older downloads, unrelated files and backups stay in place.
- **Game detection** lets you choose which launchers, shortcuts, installed apps and open windows to scan. Changing a source refreshes the list. Another source might still find the same game. Manually added entries and NVIDIA profiles remain available.
- **Automation** has copyable MCP client configurations and PowerShell commands. Choose read-only access or allow requests for interactive review.

Update checks and saved game display rules continue while VectorPanel is in the tray. If Windows cannot create a tray icon, the window stays accessible and closing it exits the app.

### Drivers

1. If you have several GPU models, choose the one to update in the header on **Drivers**. Select **Game Ready** or **Studio**. The default is Game Ready. VectorPanel looks up the latest stable driver for the selected GPU and version of Windows. The status compares version numbers. Two release channels can have the same version.
2. Select **Download** to fetch the installer from NVIDIA. A cancelled or failed download is discarded. Cancelling can take a few seconds during a read or a signature check.
3. Select **Open installer** and confirm to launch NVIDIA's interactive setup. Choose your components in that window. Close GPU-intensive applications before setup. A clean installation can reset driver preferences.
4. Run **Check for updates** again when setup finishes. Reopen VectorPanel if Windows or the driver restarts.

The updater accepts a limited set of NVIDIA HTTPS hosts and package names. It checks the product, operating system, release channel and filename, then checks Windows Authenticode and the NVIDIA Corporation publisher after download and before launch. If NVIDIA changes its web service or a model is ambiguous, use **Manual driver search**.

**Release history** lists up to 20 compatible versions. **Select rollback** selects the closest older version NVIDIA lists. Review the version, download the installer and confirm the downgrade before launching NVIDIA setup. This installs an older package. It cannot recover a specific previous driver or your old profile settings unless you saved them. Update checks always compare against the latest release.

When your installed driver matches the available release, **Download installer** lets you save another copy for a reinstall. **Reinstall** opens a confirmation before launching NVIDIA setup. An older package also carries a warning.

Both automatic checks are on by default. Disable them in **Settings → Updates & notifications** to work offline. Driver lookup requests go to NVIDIA's catalogue and driver search services and include product, OS, channel and language identifiers. Download and certificate validation also need network access. The app does not upload profile backups or installed program paths.

### Games & apps

Open **Games & apps** to browse installed programs, games or other applications. Search by name, executable or location. **Rescan** refreshes the list. The scan runs locally on a background thread. It looks for Steam libraries, Epic, GOG and Xbox manifests, Start menu shortcuts, Microsoft Store packages, registered desktop programs and applications with visible windows. It avoids full-drive scans. Game names and categories are best effort. Some games have separate executables for different renderers, launchers or tools. Choose the executable that renders the game.

Choose **Add program…** if a game is missing. Right-click a local entry to copy its path. For a manually added entry you can also choose **Remove from list**. This action preserves the game and its NVIDIA profile.

**NVIDIA profiles** searches the driver's full application catalogue by profile name or executable. This includes software you may never have installed. Several executables can share a profile, so check the target before applying changes. Choosing a local executable uses NVIDIA's application lookup. A new profile is created only when you save the first override.

### Game presets

Open **Game presets** to search the 101-game Open Game Settings catalogue offline. Use **Installed only** to narrow the list, or choose **Presets** beside a matching game in **Games & apps**.

**NVIDIA** shows recommendations recorded for the selected GPU and resolution. Check both selectors when you see **Reference hardware**. Where available, switch to **Community** for proposed, untested presets, **Historical** for older configurations or **Guide** for individual NVIDIA tips. Use **Compare with** to check another preset or your current settings. **Differences only** shows changes for settings available on both sides.

Use the **File editing** filter to see the 13 games with supported Windows configuration files.

- Black Myth: Wukong, Clair Obscur: Expedition 33, Fortnite, Hogwarts Legacy, Marvel Rivals, Remnant II and The Elder Scrolls IV: Oblivion Remastered
- Fallout 4, Skyrim Special Edition and Starfield
- Cyberpunk 2077, Grand Theft Auto V Legacy and Red Dead Redemption 2

Support varies by setting and game version. The editor requires recognized entries in standard locations. Wukong's engine and menu values must agree. Starfield's inherited quality presets stay manual. Other games are view only. Start the game once to create its settings file and set any base preset or **Manual** entries in the game. Close the game and launcher, then choose **Reload**. Clear any changes you want to skip, select **Review changes**, check the file and values, then choose **Back up and apply**. Only checked settings change.

Before each save or restore, VectorPanel verifies a complete backup in `%LOCALAPPDATA%\VectorPanel\game-backups\<game-id>`. **Restore** replaces the entire file using the latest matching backup. If the game or another tool has since edited the file, automatic restore may be unavailable. Use **Backups** on the game page to find the saved copies.

To refresh the bundled catalogue during development, rebuild the adjacent `open-game-settings` checkout, run `tools\sync-catalog.ps1` from the VectorPanel root, then rebuild VectorPanel. The script checks the local archive’s size and SHA-256 against its manifest before copying it.

### 3D settings

Choose **Global settings** for driver defaults or **Program settings** to choose a game. At wider window sizes a searchable list stays alongside the selected program. Use the categories or search within the selected category. Some settings are global only, and Resizable BAR is per program. Hardware, driver version and installed components affect availability.

- **Performance** includes foreground and background frame rate limits, low latency mode, power management, Smooth Motion and shader cache options.
- **Quality** includes antialiasing, ambient occlusion, anisotropic filtering, texture quality, image scaling and sharpening. Select Override for the anisotropic level to take effect. The Image Scaling preference cannot create additional display resolutions.
- **Display** includes refresh rate, G-SYNC policy and global mode, adaptive sync, RTX HDR and RTX Dynamic Vibrance where supported.
- **DSR** opens [desktop resolutions or a game rule](#dsr-and-dldsr). These are saved separately from NVIDIA profile overrides.
- **Advanced** includes OpenGL, Vulkan, CUDA system memory fallback, indicators and render queue settings.

Green dots mark overrides. Amber dots mark pending edits. Click a numeric value to enter a number or drag it. **Reset** removes a user override, returning to NVIDIA's preset or the inherited value. **Reset shown overrides** stages resets for the current category and search results. Unknown custom overrides are protected. Use **Review changes** to see both direct edits and linked settings before choosing **Apply changes**.

VectorPanel checks for changes made by other tools before saving and reads settings back afterwards. If a conflict is reported, discard the staged edits, reload and review again. Restart the affected game. A successful save confirms the driver profile values. A game's renderer or anti-cheat policy can still prevent an effect.

### DLSS overrides

1. Select a game in **Games & apps** and open **DLSS**, or use **3D settings → Global settings → DLSS**.
2. Choose the driver or game version of Super Resolution, Ray Reconstruction and Frame Generation. You can also choose models, override quality modes, enter custom rendering scales and force DLAA. The editor stages linked settings such as the Super Resolution model policy when applicable.
3. Review and apply changes, then enable the relevant feature in a compatible game. VectorPanel uses driver settings. It does not modify game files, download replacement DLLs or add DLSS to unsupported games.

Super Resolution and Ray Reconstruction controls require a detected GeForce RTX card. Frame Generation controls start at RTX 40 series. Multi Frame Generation, fixed and dynamic multipliers and Neural Rendering controls require a detected RTX 50 series card and a suitable driver. The available model and quality combinations vary by title. The editor cannot determine compatibility for every executable.

### Backups

**Back up** saves a manual snapshot of the displayed profile. VectorPanel also saves one before every apply. Under **Backups**, select **Review restore** to stage a previous set of overrides. Backups made by VectorPanel 0.1 can still be restored. Only supported driver profile settings are covered. Inherited values remain inherited, and unrelated profile settings are untouched. Restoring does not delete newly created profiles or restore old driver packages.

### Displays

- **Display mode** offers resolutions, integer refresh rates and rotations for active progressive 32-bit displays. Windows validates a proposed mode before preview.
- **Output colour** offers driver-tested combinations of format, bit depth and RGB dynamic range for the selected NVIDIA output.
- **Desktop colour** adjusts digital vibrance and hue on supported outputs. Use **Use defaults** to stage the values reported by NVIDIA.
- **DSR / DLDSR** lists resolutions above the monitor's native size and manages per-game switching.

A preview changes the actual display. Confirm it within 15 seconds to keep it. Revert or timeout attempts to restore the original values. Finish any active confirmation before closing the window. Avoid hot-plugging monitors, changing the same settings elsewhere or terminating the process during a preview. Profile backups do not capture display state.

**More controls** opens the installed NVIDIA or Windows controls for desktop scaling, Surround, PhysX processor choice, CUDA and OpenGL GPU selection, and detailed desktop colour calibration. A link to NVIDIA software requires that software to be installed.

### Display layout and custom resolutions

Open **Layout → Arrange displays** on an extended desktop. Drag the monitor rectangles to arrange them, choose the primary display and preview the result. Mirrored displays and ambiguous configurations are unsupported.

**Layout → Custom resolution** supports progressive 32-bit modes on a directly connected NVIDIA output with default rotation. Enter dimensions and refresh rate within your monitor's specifications. Select automatic, CVT or CVT reduced blanking. **Check timing** asks the driver to calculate a signal without switching. A successful calculation cannot guarantee the display accepts the signal. **Preview mode** changes the real output. Keep the layout or save the mode within 15 seconds. Cancel and timeout attempt to restore the previous display state. A driver may refuse to save or enumerate custom modes.

### RTX Video

Open **RTX Video** to inspect playback enhancement activity, select Super Resolution quality or toggle RTX Video HDR for supported video players. Auto and Off depend on driver support. Enable Windows HDR on an eligible display before enabling video HDR. Playback activity and the saved setting are shown separately. These global controls use private NVIDIA interfaces and verify each change by reading it back. They are separate from per-game RTX HDR.

### Performance

Select a physical NVIDIA GPU to see up to 60 one-second samples of load, temperature, power, memory, clocks and fan speed. **Show overlay** places a click-through window over windowed and borderless applications. In **Performance → HUD display**, select a second monitor to keep stats visible beside the game. The HUD falls back to the primary display if that monitor disconnects. With a game integration active, primary HUD readings, the quick menu and recording timer appear inside the focused game.

Choose which readings to show, adjust the text and offsets, then save a HUD layout and assign it to a game. Windows supplies CPU load, CPU clock and RAM use. CPU temperature and power require the HWiNFO feed shared through RustBurner.

Supported cards can reduce the power limit in whole watts up to the factory setting, restore the factory limit or undo the most recent change in this session. The fan boost runs automatic fans at full speed for 30 seconds and attempts to return them to automatic control on timeout, early stop or normal exit. Review each change. Drivers can restrict writes. Avoid simultaneous tuning tools. Clock offsets, voltage editing and custom fan curves are unavailable.

### Game frame statistics

The media bundle includes [PresentMon 2.5.1 x64](https://github.com/GameTechDev/PresentMon/releases/tag/v2.5.1). For a standalone build, use **Performance → Choose PresentMon** and select the original `PresentMon-2.5.1-x64.exe`. VectorPanel verifies its SHA-256. Select a PID and start monitoring, or enable automatic tracking of recognised games. Windows may restrict access to the event trace. VectorPanel runs at your current permission level.

FPS and frame time use the last second of presents on the busiest swap chain. The 1% and 0.1% lows use up to 30 seconds of frame intervals and need 100 and 1,000 samples respectively. PresentMon can also report time from present to render completion and display when available. These timings exclude input latency. Enable session reports to export JSON summaries and RustCap-compatible CSV data to `%LOCALAPPDATA%\VectorPanel\Benchmarks`. Layouts and monitoring preferences live in `performance.json`.

**Follow foreground games** starts when the HUD or Performance page is visible or when **Save reports for each session** is on. Automatic reports include frames presented while tabbed out and finish when the game exits, another recognised game takes focus or you stop the benchmark.

**DLSS activity** reads [NVIDIA NGX feedback](https://github.com/NVIDIA/nvapi/blob/main/nvapi.h#L19654-L19734) for a running process on compatible R570 or later drivers. Select a game or enable **Follow foreground games for DLSS**. This also works without PresentMon. Enable **DLSS activity** in the HUD layout for an in-game reading. The current benchmark takes priority. The panel polls once a second and discards readings after three seconds.

The driver can report Super Resolution, Ray Reconstruction and Frame Generation evaluation, preset, quality, scale ratio and a target frame count. Driver feedback may persist between frames. A target is different from a measured delivery rate. Unreported settings stay unknown. **DLSS driver overrides** still shows saved profile choices separately. PresentMon may separately identify Intel XeSS-FG and AMD AFMF frames.

### Alt+Z overlay

Enable **Settings → General → Open overlay with Alt+Z** or choose **Open overlay** in Capture or the tray menu. If another app owns Alt+Z, change its shortcut first. Opening the menu starts no capture. In windowed and borderless games, press **Esc** to go back, or **Alt+Z** to close it. The gear opens recording, audio, performance and shortcut controls. Click the current capture source at the bottom of the menu to change it. The optional timer shows capture and microphone status.

The desktop menu uses a Windows window above the game, including in windowed and borderless DirectX 12 and Vulkan titles. It opens on the display that contains the foreground window. It takes focus while open, which may pause the game. Recording, Instant Replay and screenshot shortcuts use the selected capture source even when the menu is closed.

Enable capture notifications to see status changes. **Hide overlay from screen captures** asks Windows to exclude the desktop menu, HUD, timer and notices. Some recorders and display paths can still include them. Check a short recording first.

#### Optional integrations

Configure these under **Settings → Automation**. Each requires its own software.

- **Companion apps** opens RustBurner and lets you open a report or compare two benchmark CSVs in RustCap. Select trusted executables on this PC.
- **Broadcast** connects to OBS Studio’s local WebSocket v5 server. Refresh the scene list, choose a scene and control recording or streaming. Review the output and destination in OBS before going live. The password stays in memory.
- **Assistant** uses [Ollama](https://docs.ollama.com/api/chat) on this PC. Start Ollama and use **Find local models** to select an installed model. **Ask** sends your question, available HUD readings and capture mode to the loopback endpoint. Answers are text only. VectorPanel does not download models. Keep Ollama in local-only mode if you want to prevent cloud use.

#### Rendering inside a game

For native rendering, the application developer must integrate VectorPanel’s Direct3D 11 DLL. Windows then loads the DLL when that application starts. The game calls the renderer before presenting each frame. Selecting an executable in Settings does not add that support.

1. Enable **Settings → General → Open overlay with Alt+Z** and **Enable native in-game rendering**.
2. Under **Per-game overlay**, choose a game from **Games & apps** or browse to the game's executable.
3. Choose a mode. For either native mode, confirm that the game includes and permits the integration. Select **Save choice**.

- **Desktop only** is the default for unlisted games. Use this when support or anti-cheat compatibility is uncertain.
- **Automatic** uses a connected native renderer while the approved game has focus. If it disconnects, the next Alt+Z uses the desktop menu where possible. A disconnect never opens a window on its own.
- **In-game only** keeps the desktop menu, timer and HUD hidden while that game has focus, even without a working renderer. Independent capture shortcuts stay available.

VectorPanel saves choices locally by full executable path. Moving a game requires a new choice. A replacement at the same path inherits the choice. Review choices after game updates. **Remove choice** restores the desktop default. Switching off native rendering pauses all choices.

When Windows reports exclusive Direct3D fullscreen, VectorPanel avoids opening a focusable desktop menu. Detection is best effort. Use borderless mode if the game lacks native support.

Use the DLL from the same build as the desktop app. This preview uses a native-only connection. Earlier preview integrations cannot connect. A 1.5-second heartbeat timeout closes the menu and releases its keys. A returning heartbeat allows reconnection. The native renderer must also confirm menu submission before the menu keys become active. If the heartbeat continues but submission stops for 1.5 seconds, switch away from the game and back to retry.

See `extras/native-d3d11/README.md` for the 32-bit and 64-bit demos, integration guide and tests. The desktop app does not install anything in games or attach to unmodified processes.

**Alt+Z** opens and closes the keyboard menu. While open, **Alt+1** takes a screenshot, **Alt+2** toggles recording, **Alt+3** toggles instant replay, **Alt+4** saves the replay, **Alt+5** mutes or unmutes the microphone and **Alt+6** toggles stats. Conflicting shortcuts are marked unavailable. Games may also see these keys. **Render FPS** estimates the frame rate from overlay draw calls when FPS is selected and no fresh PresentMon data is available for that game. Graphs, filters, photo editing and detailed settings stay on the desktop. The photo shortcut saves to Gallery for later editing.

Capture still uses the window or entire display and audio selected in VectorPanel. In-game rendering cannot guarantee that a particular game will record correctly. The HUD and menu may appear in videos. The desktop app leaves game files alone and accepts no capture commands through the overlay connection.

Under **Alt+Z → Settings → Display colour**, choose a monitor and preview NVIDIA digital vibrance and hue for 15 seconds. This changes the whole display, including other apps. Keep or revert the preview. Closing the panel before confirmation requests rollback. Driver support varies. These controls do not apply Freestyle shaders to a game.

In **Capture → Shortcuts**, enable only the actions you want. Each shortcut works while VectorPanel runs, including in the tray. Turn it off to rebind it. The menu shows active bindings. Shortcuts act immediately and use the chosen window or the entire selected display. Very short key taps can be missed.

| Action | Suggested shortcut, off by default |
| --- | --- |
| Save a screenshot | Alt+F1 |
| Take and edit a photo | Alt+F2 |
| Open or close game filters | Alt+F3 |
| Show or hide statistics | Alt+R |
| Start or stop recording | Alt+F9 |
| Start or stop instant replay | Alt+Shift+F10 |
| Save the replay buffer | Alt+F10 |
| Mark a moment and save after the selected delay | Alt+F11 |

### Game filters

Open **Alt+Z → Game filters** or **Capture → Game filters** and choose a game window. This also sets your recording source. Adjust colour, sharpening, bloom, grain, vignette, letterboxing and accessibility settings. **Import .cube LUT** accepts 3D colour tables from 2 to 65 samples per axis. **Save profiles** stores three looks and a selected slot. Enable **Use game profiles** for separate looks per executable. Starting live preview and applying a look to media each require a separate choice. The RTX shortcut opens the existing NVIDIA 3D profile controls for RTX HDR and Dynamic Vibrance where supported.

The **Adaptive** preset adjusts colour, local contrast and the tone curve. **Native HDR** retains a game’s linear scRGB highlights during grading. **SDR → HDR** expands bright regions using paper white, peak white and highlight strength. It may brighten game UI too and cannot recover details clipped by the game. These effects run in VectorPanel’s shader, independently of NVIDIA’s RTX filters.

- **Start live preview** captures the selected window through Windows Graphics Capture. A Direct3D 11 shader draws a click-through layer while the game or the VectorPanel overlay has focus. Use windowed or borderless mode. HDR preview requires Windows HDR on the game’s monitor. The extra frame can add latency. Switching apps hides the layer while capture continues. Choose **Stop preview** to end the capture. You can return to **Game filters** from the tray menu. Closing, minimizing or resizing the game can stop the preview. Windows may draw a capture border.
- **Apply to captures** uses the same shader on screenshots, photos, recordings and instant replays from that window. Preview and export are independent. Leave this switch off to keep clean media. Stop recording or replay before changing the filter. Selecting a different source clears the switch.

### Game cameras

Open **Capture → Game cameras** or **Alt+Z → Settings → Game cameras**. League replays and X-Plane 12 support camera adjustments, three session bookmarks and restore. Skyrim Special Edition, Fallout 3 and Fallout New Vegas use their built-in PC console and optional photo presets. See [game camera setup](docs/replay-camera.md) before using them.

### Recording and instant replay

The media bundle checks the adjacent FFmpeg against the SHA-256 pinned at build time. In a standalone build, open **Capture → Recording** and select a trusted Windows [FFmpeg executable](https://ffmpeg.org/download.html#build-windows). **Check support** lists the capabilities it reports. Actual support depends on your hardware and driver. SDR screenshots work without FFmpeg.

- **Game window** uses [Windows Graphics Capture](https://learn.microsoft.com/en-us/windows/uwp/audio-video-camera/screen-capture) for screenshots, recording and replay. Start the game, select a visible top-level window and keep it open at the same size. Minimizing, resizing or closing the window stops capture. The app never switches to the desktop automatically. The source mode is saved. Window names and handles stay in memory. For manual selection, choose a window again after restarting the app. This path reads frames back from the GPU, so start with 30 or 60 FPS.
- **Follow the active game** recognises library games, manually added programs and saved game profiles by full executable path. Select a game and use **Remember quality for this game** to save encoder and replay settings. Automatic replay and its microphone require separate opt-ins. A replacement executable at the same path inherits the choices. Manual captures stay on their original window.
- **Display** chooses the entire primary or a specific connected monitor. Notifications, other windows and overlays may appear in your captures. GDI uses `gdigrab`. Desktop Duplication uses `ddagrab` and can keep native-size video on the GPU. Use GDI for rotated screens. Reconnect or reselect an unavailable display before capturing.
- **Quality** offers H.264, HEVC or AV1 through NVIDIA NVENC and H.264 through software x264. Set 5–250 Mb/s, a native or capped output size and a target of 30, 60, 120 or 240 FPS. A high target can repeat frames when the source, GPU or display cannot keep up. GDI uses SDR. Use Native HDR filtering for tone mapping when saving an HDR game window to SDR. Protected content may be unavailable.
- **HDR video** uses 10-bit BT.2020 PQ for recording and replay. Choose NVENC HEVC or AV1 and enable **HDR video (10-bit PQ)**. Native HDR requires Windows HDR and HDR content. Display capture uses Desktop Duplication on the default graphics adapter. Game-window capture uses [Windows Graphics Capture in FP16](https://learn.microsoft.com/en-us/windows/apps/develop/media-authoring-processing/screen-capture) with twice the pixel transfer size of SDR. Start with 30 or 60 FPS. Both paths require FFmpeg with Vulkan and libplacebo support.
- **HDR screenshots (16-bit PNG)** saves PQ colour information from the selected game window or HDR display. Gallery previews and edits use SDR. To expand an SDR window, choose **SDR → HDR** and **Apply to captures** in Game filters, then enable the HDR video or screenshot switch. Expansion can save HDR files without an HDR monitor. Reapply filters after selecting a different source or restarting.
- **Record** writes one MKV. **Instant replay** keeps a rolling disk buffer for 15 or 30 seconds or 1–20 minutes. These modes run separately. Save the replay before stopping or exiting. Allow extra disk space for the snapshot and exported clip. Capture continues in the tray.
- **During capture**, Ctrl+Shift+F8 saves a replay and Ctrl+Shift+F9 stops capture when Windows grants those shortcuts. See Capture for registration status.
- **Audio** starts off. In window mode, enable **Record game audio** for the selected process and its children. Other windows of that app can be audible. [Windows process loopback](https://learn.microsoft.com/en-us/samples/microsoft/windows-classic-samples/applicationloopbackaudio-sample/) requires build 20348 or later. Unavailable game audio never falls back to system sound. In display mode, system sound includes calls and notifications on the default playback device. Choose the default input or a specific microphone, then adjust each gain separately. A disconnected selected microphone prevents capture. Mix into one stereo AAC track or enable a separate microphone track when capturing both sources. Some players play only the first track. Use a recent FFmpeg with AAC and `-shortest_buf_duration`.
- **Push to talk** uses Mouse 4, Mouse 5, Right Ctrl or Right Shift while microphone capture is active. Games still receive those keys. Mute overrides push-to-talk for the current session. With push-to-talk off, an enabled microphone starts live each time.
- **Storage** can sort captures into game folders and limit managed video storage. Automatic deletion is off by default. When enabled it removes the oldest tracked videos first and protects favourites. Untracked files and temporary replay buffers require separate space.

### Gallery and highlights

**Import RustCap media** copies an original RustCap PNG or MP4 of up to 80 MiB into `Games\RustCap` under your capture folder. The original stays in place. Imported copies are outside automatic recording cleanup.

**Screenshot** saves a cursor-free PNG. **Photo mode** saves the same image and opens it in the Gallery editor. It uses the current view without pausing the game or moving its camera. Choose a landscape, square or portrait crop, position the frame and adjust brightness, contrast and saturation. Vivid and Mono are available as presets. Saving an edit creates a new PNG and keeps the original. Optional 2× Lanczos scaling enlarges the cropped image up to the input size limit of 8.3 megapixels. It cannot reveal additional game detail.

**Gallery** searches captures by name and game folder. Mark favourites, play clips inline, scrub the timeline and switch audio tracks. Use lossless MKV trimming for keyframe-aligned cuts, or re-encode SDR video for precise MKV or MP4 cuts. GIF exports are limited to 30 seconds and 640 pixels. HDR video supports lossless MKV copies. Exports keep the original file.

**Capture → Highlights → Mark moment** schedules a replay save after 2–8 seconds in any game. Start instant replay separately. Nearby moments share one save. Stopping replay cancels pending markers. Check your selected capture source before enabling automatic highlights.

- **Counter-Strike 2** supports kills, headshot kills, assists and multikills in a round. **Dota 2** supports hero kills and assists. Both need one local Game State Integration file per game. The game can continue sending local updates after VectorPanel closes. See [setup, privacy and removal](docs/game-highlights.md).
- **League of Legends** supports champion kills, assists and multikills through Riot’s local [Live Client Data API](https://developer.riotgames.com/docs/lol#game-client-api_live-client-data-api). Before distributing a version with Riot integrations, review and complete [Riot’s registration and audit process](https://developer.riotgames.com/policies/general).
- **Local game logs** can match Minecraft Java events in English or a custom text rule in a selected UTF-8 log. Configure rules and start replay before testing. See the [highlights guide](docs/game-highlights.md).

Capture preferences live in `capture.json`, with separate `shortcuts.json` and `highlights.json` files. Media defaults to `Videos\VectorPanel` under your Windows profile. Capture and overlay code draws on RustCap and RustBurner. See [Third-party software](THIRD_PARTY.md) for source details and licenses.

Some settings use community-documented private NVAPI functions. Extended profile controls are limited to IDs the loaded driver advertises and the editor recognises. A driver update may change their availability or behaviour. A control labelled **Driver default** has no explicit value reported by the driver.

### DSR and DLDSR

Open **Displays → DSR / DLDSR → Resolutions** or **3D settings → Global settings → DSR**. Select an independent NVIDIA display. VectorPanel uses its preferred resolution and lists higher modes with a matching aspect ratio and orientation. A 3840 × 2160 display might offer 5120 × 2880 (1.78×) or 5760 × 3240 (2.25×). The multiplier compares total pixel counts. Windows mode listings alone cannot tell you whether NVIDIA uses classic DSR or DLDSR.

You can use modes the driver already exposes without NVIDIA Control Panel or the NVIDIA App. Choose a refresh rate and select **Preview mode** to try it on the desktop. **Keep changes** saves it as the Windows default. **Save preset** remembers the selection for later without applying it.

#### Switch automatically for a game

1. In **Games & apps**, select the installed game's executable and open **DSR**. A name from the NVIDIA profile catalogue alone is insufficient.
2. Choose the monitor, resolution and refresh rate. Select **Test & save**, then **Save rule** within 15 seconds if the picture looks right. Saving restores the previous desktop immediately. If the mode is already active, choose **Save rule** directly.
3. Leave VectorPanel running in the foreground, minimized or in the tray and launch the game normally. The rule temporarily changes the desktop for that monitor. Borderless games usually follow the desktop. An exclusive fullscreen game may select its own mode.

Rules match the exact executable path and apply on a new launch. Restart a game that was already running when switching started. Only one rule runs at a time. Overlapping launches are skipped. VectorPanel checks that the saved monitor and mode are still available before switching. If you move the game or reconnect the monitor to another port, you may need to recreate the rule.

Use **Displays → DSR / DLDSR → Game rules** to pause switching, remove a rule or choose **Undo last edit** to recover the previous rules, presets and pause state.

VectorPanel attempts to restore the prior desktop when the last matching process exits, when you pause switching or when you close VectorPanel normally. A mode chosen elsewhere takes precedence. After an interruption, try **Presets → Previous desktop** if the latest backup is for this monitor, or select **Native** under **Resolutions**.

#### Experimental driver settings

Open **Displays → DSR / DLDSR → Driver settings**. Access is optional. Existing resolutions, presets and game rules work with standard permissions.

1. **Read the settings.** If Windows restricts access, choose **Read as administrator** and approve the Windows User Account Control (UAC) prompt. A separate instance of VectorPanel reads the selected monitor once and exits. The main window keeps its original permissions. This step does not authorise a write.
2. **Save a snapshot.** **Back up driver settings** saves the displayed values locally without another prompt. **Clear snapshot** forgets the in-memory values and pending edits. Saved backups remain available.
3. **Review a change.** Return to native resolution. On supported GeForce RTX displays, select **DLDSR 1.78×**, **2.25×**, both or neither. Adjust **Smoothness** if desired. Legacy v1 settings offer classic DSR factors. Choose **Review changes**. To restore a complete set from the same monitor and driver version, choose **Review restore** beside a matching backup.
4. **Approve one write.** Check the current and proposed settings, tick **Allow one SYSTEM operation for this change** and choose **Back up and apply**. VectorPanel saves an automatic backup under your user account. Approve the Windows administrator prompt, then check the monitor and changes in the helper’s final confirmation. You can cancel either prompt. Each write requires fresh consent.
5. **Check Windows modes** compares the saved factors with the resolutions Windows actually lists. When changing factors, you can opt into a live refresh if the lists differ. This can briefly blank the display. A matching size alone cannot confirm smoothness or distinguish DSR from DLDSR.
6. If the refresh leaves a verified DLDSR mismatch, **Review GPU restart** can appear for the same local NVIDIA adapter. Save all work first. This interrupts every application using the GPU and may close VectorPanel. A new approval is required, including an administrator read if needed and Windows approval for a single device restart. VectorPanel never disables the device or reboots Windows. Reopen the app and check Windows modes if necessary. A physical display reconnect or manual Windows restart may still be required. To undo a change, restore the previous backup and check again.

Direct DLDSR editing requires an NVIDIA GeForce RTX display connection, driver 511.23 or later and an existing, recognised 10-slot table that is empty or contains only DLDSR factors. VectorPanel checks it can reproduce both scaling fields byte for byte. Mixed and classic modern tables retain the matching-backup workflow. VectorPanel does not create missing registry entries.

The displayed resolutions are estimates until Windows lists the modes. **Listed** means the resolution is already available. A verified write confirms that the settings were saved. Activation remains experimental and depends on the driver and display configuration.

After confirmation, a temporary Windows service runs as SYSTEM for one change. It can update only the two NVIDIA scaling fields on the matching monitor’s existing key. It checks the original data, stages the changes in a registry transaction and verifies the result. If the format is unsupported, the data has changed or a permission check fails, refresh and review the settings again. VectorPanel leaves NVIDIA’s registry permissions intact.

VectorPanel uses no scripts or scheduled tasks for these changes. It removes the service and its private files in Program Files after use. An interruption can leave a service entry or files behind. If a request is interrupted, read the current settings again before retrying.

### Local CLI and MCP

Open **Settings → Automation** to copy a client configuration for this executable. Configure your client to launch `vector-panel.exe` with `mcp` as its argument over standard input and output. Use `mcp --review` to additionally accept requests for an on-screen review. No network port or service is installed. Stop the client process before replacing the executable and restart it after updating.

The read-only tools can query system information, live GPU readings, display modes, driver history, app updates, detected games, presets, local game settings, NVIDIA profiles and backup metadata. They can also preview a profile change without applying it. Clients can see personal data such as game names and preferences. Use a trusted client. Only the explicit update checks contact NVIDIA or GitHub.

In PowerShell, pipe the output of the Windows GUI executable to wait for the result. Pass a JSON object on standard input using `-` to avoid shell quoting issues.

```powershell
.\vector-panel.exe cli tools | Out-String
.\vector-panel.exe cli gpu_metrics | Out-String
'{"query":"Cyberpunk"}' | .\vector-panel.exe cli list_presets - | Out-String
'{"profile":"global","query":"DLSS"}' | .\vector-panel.exe cli read_profile - | Out-String
'{"profile":"global","backup_only":true}' | .\vector-panel.exe cli --review review_profile - | Out-String
```

- `hud_metrics` reads recent numeric frame timings, FPS, lows, GPU, CPU, RAM and DLSS override feedback from the running app. It starts no capture or monitoring. Unavailable readings are null. `gpu_metrics` can take a fresh GPU sample independently.
- Use `list_profiles` for the exact name, then `read_profile` for IDs and allowed values. Give `preview_profile` a profile and an array named `changes` containing `id` and `value` pairs. An explicit null resets an override. To preview a restore, use only `restore_id` from `list_backups`.
- With review enabled, `review_profile` opens the same change in a separate window. It can also request a manual backup or restore. `review_game` uses a game ID and an exact GPU/resolution pair or community preset returned by `game_settings`. Supply `labels` to limit the proposal to specific editable differences.
- `capture_status` reports the running copy’s capture mode, replay readiness, HUD, microphone setting and review availability without exposing media or paths. With `--review`, `review_capture` accepts an `action` of `record`, `replay`, `save_replay` or `stop`. The running app asks for confirmation on its current source. A request acknowledgement only confirms delivery. Query the status again after approval.
- Review the target and changes, then approve or cancel inside VectorPanel. Driver installation, GPU tuning and privileged display operations are unavailable to MCP.

## Data and source

Local data lives under `%LOCALAPPDATA%\VectorPanel`. Preferences are in `settings.json` and manually added executable paths are in `programs.json`. The `backups` directory holds per-profile JSON with application paths, and `downloads` holds driver packages. Files remain there until you remove them. Uninstalling VectorPanel leaves changes saved through Windows and NVAPI in effect.

`display-modes` holds the current rules and presets in `settings.json`, the previous edit in `previous.json` and the latest desktop recovery mode in `last-desktop.json`. Driver scaling backups are in `scaling`. These local files can include executable paths and monitor identifiers, including a serial number. VectorPanel does not upload them.

Build with a current stable Rust MSVC toolchain, Visual Studio C++ build tools and the Windows SDK. The project uses edition 2024. The executable embeds Host Grotesk Regular, Medium and SemiBold from `assets/fonts`. The NVAPI import library comes with `nvidia-profile-sys`. The build script compiles the DSR service from `src/scaling/service` in the same locked Cargo workspace and embeds it in the portable executable. Building the app does not register or start the service.

```powershell
cargo build --locked --release
.\target\release\vector-panel.exe
```

For a local portable bundle run `tools\package-media.ps1 -FFmpegDirectory <build> -PresentMonDirectory <folder>`. Use a trusted build with `bin\ffmpeg.exe` and `LICENSE.txt` plus the original PresentMon 2.5.1 x64 console and `LICENSE.txt`. This produces a separate `with-media` ZIP in `dist\media`. Use the five-file archive for the signed updater. Review the redistribution obligations in [Third-party software](THIRD_PARTY.md) before sharing a bundle.

### Checks

```powershell
cargo fmt --all --check
cargo clippy --workspace --release --locked --all-targets --all-features -- -D warnings
cargo test --workspace --locked --release
cargo test --locked --release -- --include-ignored --skip app_release::tests:: --skip game_settings:: --test-threads=1
```

The last command adds hardware and network checks. It expects an NVIDIA GPU, an active Windows display, the NVIDIA installer core, Microsoft Edge and access to NVIDIA’s driver service. The checks include local program discovery, NVIDIA profile enumeration, colour queries, Windows CDS_TEST mode validation and exercising preset choices and numeric endpoints in an unsaved driver session. They never install drivers, save driver settings or change the live display. DSR tests validate proposed changes with synthetic data. The read-only DSR query reports restricted access as an unavailable feature. A passing run does not verify a live SYSTEM write.

Run `cargo test --locked --bin vector-panel game_settings:: -- --ignored --nocapture` on a PC with settings for all four supported games to preview edits in memory. The checks leave the original files in place.

Use `cargo test --locked --bin vector-panel app_release::tests::live_update_check -- --ignored --exact` to check release metadata. To check the latest signed package without installing it, run `cargo test --release --locked --bin vector-panel app_release::tests::verify_published_package -- --ignored --exact`. This requires read access to a signed stable release.

For a visual smoke test, run `cargo run --locked --release --features ui-smoke-test`. This optional build renders the app offscreen, captures each view in dark mode under `target/ui-smoke` and light mode under `target/ui-smoke/light`, then exits without saving a theme preference. Captures may include installed game names, executable paths and hardware details. Set `VECTOR_PANEL_COMPACT=1` to check the minimum size. Rebuild without that feature to run the normal interactive app.

Use `tools/package.ps1` to build the portable and source archives. Packaging also requires Python 3.9+ with the Rust toolchain documentation installed. Use `tools/package-native.ps1` for the optional Direct3D 11 developer package. See [third-party notices](THIRD_PARTY.md). The application source is [MIT licensed](LICENSE). NVIDIA and GeForce are trademarks of NVIDIA Corporation.

### Signing app updates

VectorPanel uses ECDSA P-256 with SHA-256. The signing tool uses the current Windows account's `VectorPanel.Release.v1` key. The repository and source ZIP contain only the public key at `assets/update-key.blob`. Normal builds and signature verification need no signing key. Keep access to the signing account. Changing keys requires a trusted manual upgrade for clients with the old key.

For a new version, bump both package versions, update the lock file, run the checks and package from the reviewed checkout. Review the five files and the SHA-256 shown by `tools\package.ps1`. Use the digest of that exact ZIP when signing. The examples use PowerShell from the repository root.

```powershell
$zip = '.\dist\VectorPanel-0.9.0-windows-x64.zip'
.\tools\sign-update.ps1 -Sign -Package $zip -ExpectedSha256 '<reviewed SHA-256>'
.\tools\test-sign-update.ps1 -Package $zip
cargo test --locked --bin vector-panel app_release::tests::verify_local_package -- --ignored --exact
```

To check a downloaded pair with a trusted copy of the public key, place the signature beside the ZIP and run `.\tools\sign-update.ps1 -Verify -Package $zip`. Keep the private key in the Windows key store. `-PublicKey` prints the account's public key. `-Initialize` is only for first-time key creation and refuses to overwrite an existing key.

Packaging and signing are local operations. When preparing a private GitHub release, keep the unchanged portable ZIP, its matching `.zip.sig` and the source ZIP together on the same stable `vX.Y.Z` release in `soyjxck/VectorPanel`. The updater ignores drafts and prereleases.
