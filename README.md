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

Update checks and saved game display rules continue while VectorPanel is in the tray. If Windows cannot create a tray icon, the window stays accessible and closing it exits the app.

### Drivers

1. If you have several GPU models, choose the one to update in the header on **Drivers**. Select **Game Ready** or **Studio**. The default is Game Ready. VectorPanel looks up the latest stable driver for the selected GPU and version of Windows. The status compares version numbers. Two release channels can have the same version.
2. Select **Download** to fetch the installer from NVIDIA. A cancelled or failed download is discarded. Cancelling can take a few seconds during a read or a signature check.
3. Select **Open installer** and confirm to launch NVIDIA's interactive setup. Choose your components in that window. Close GPU-intensive applications before setup. A clean installation can reset driver preferences.
4. Run **Check for updates** again when setup finishes. Reopen VectorPanel if Windows or the driver restarts.

The updater accepts a limited set of NVIDIA HTTPS hosts and package names. It checks the product, operating system, release channel and filename, then checks Windows Authenticode and the NVIDIA Corporation publisher after download and before launch. If NVIDIA changes its web service or a model is ambiguous, use **Manual driver search**. Automatic driver installation, historical driver selection and rollback are outside this version.

When your installed driver matches the available release, **Download installer** lets you save another copy for a reinstall. **Reinstall** opens a confirmation before launching NVIDIA setup. An older package also carries a warning.

Both automatic checks are on by default. Disable them in **Settings → Updates & notifications** to work offline. Driver lookup requests go to NVIDIA's catalogue and driver search services and include product, OS, channel and language identifiers. Download and certificate validation also need network access. The app does not upload profile backups or installed program paths.

### Games & apps

Open **Games & apps** to browse installed programs, games or other applications. Search by name, executable or location. **Rescan** refreshes the list. The scan runs locally on a background thread. It looks for Steam libraries, Epic, GOG and Xbox manifests, Start menu shortcuts, Microsoft Store packages, registered desktop programs and applications with visible windows. It avoids full-drive scans. Game names and categories are best effort. Some games have separate executables for different renderers, launchers or tools. Choose the executable that renders the game.

Choose **Add program…** if a game is missing. Right-click a local entry to copy its path. For a manually added entry you can also choose **Remove from list**. This action preserves the game and its NVIDIA profile.

**NVIDIA profiles** searches the driver's full application catalogue by profile name or executable. This includes software you may never have installed. Several executables can share a profile, so check the target before applying changes. Choosing a local executable uses NVIDIA's application lookup. A new profile is created only when you save the first override.

### Game presets

Open **Game presets** to search the 101-game Open Game Settings catalogue offline. Use **Installed only** to narrow the list, or choose **Presets** beside a matching game in **Games & apps**.

**NVIDIA** shows recommendations recorded for the selected GPU and resolution. Check both selectors when you see **Reference hardware**. Where available, switch to **Community** for proposed, untested presets, **Historical** for older configurations or **Guide** for individual NVIDIA tips. Use **Compare with** to check another preset or your current settings. **Differences only** shows changes for settings available on both sides.

VectorPanel can edit the game files for **Cyberpunk 2077**, **Fallout 4**, **Grand Theft Auto V Legacy** and **Red Dead Redemption 2**. Other games are view only. Start the game once to create its settings file and set any base preset or **Manual** entries in the game. Close the game and launcher, then choose **Reload**. Clear any changes you want to skip, select **Review changes**, check the file and values, then choose **Back up and apply**. Only checked settings change.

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

**More controls** opens the installed NVIDIA or Windows controls for features outside this editor. Desktop scaling, custom resolutions, multi-display layout, Surround, PhysX processor choice, CUDA and OpenGL GPU selection, video enhancements and detailed desktop colour calibration still need external controls. A link to NVIDIA software requires that software to be installed.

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
5. **Refresh the available resolutions** after a successful write. If Windows still lists the old modes, power the display off and back on using its physical button or remote, then refresh again. Some displays keep their connection active in standby. Restart Windows manually if the modes still have not updated. VectorPanel does not restart the graphics driver. To undo a change, restore the previous backup and repeat this check.

Direct DLDSR editing requires an NVIDIA GeForce RTX display connection, driver 511.23 or later and an existing, recognised 10-slot table that is empty or contains only DLDSR factors. VectorPanel checks it can reproduce both scaling fields byte for byte. Mixed and classic modern tables retain the matching-backup workflow. VectorPanel does not create missing registry entries.

The displayed resolutions are estimates until Windows lists the modes. **Listed** means the resolution is already available. A verified write confirms that the settings were saved. Activation remains experimental and depends on the driver and display configuration.

After confirmation, a temporary Windows service runs as SYSTEM for one change. It can update only the two NVIDIA scaling fields on the matching monitor’s existing key. It checks the original data, stages the changes in a registry transaction and verifies the result. If the format is unsupported, the data has changed or a permission check fails, refresh and review the settings again. VectorPanel leaves NVIDIA’s registry permissions intact.

VectorPanel uses no scripts or scheduled tasks for these changes. It removes the service and its private files in Program Files after use. An interruption can leave a service entry or files behind. If a request is interrupted, read the current settings again before retrying.

## Data and source

Local data lives under `%LOCALAPPDATA%\VectorPanel`. Preferences are in `settings.json` and manually added executable paths are in `programs.json`. The `backups` directory holds per-profile JSON with application paths, and `downloads` holds driver packages. Files remain there until you remove them. Uninstalling VectorPanel leaves changes saved through Windows and NVAPI in effect.

`display-modes` holds the current rules and presets in `settings.json`, the previous edit in `previous.json` and the latest desktop recovery mode in `last-desktop.json`. Driver scaling backups are in `scaling`. These local files can include executable paths and monitor identifiers, including a serial number. VectorPanel does not upload them.

Build with a current stable Rust MSVC toolchain, Visual Studio C++ build tools and the Windows SDK. The project uses edition 2024. The executable embeds Host Grotesk Regular, Medium and SemiBold from `assets/fonts`. The NVAPI import library comes with `nvidia-profile-sys`. The build script compiles the DSR service from `src/scaling/service` in the same locked Cargo workspace and embeds it in the portable executable. Building the app does not register or start the service.

```powershell
cargo build --locked --release
.\target\release\vector-panel.exe
```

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

Use `tools/package.ps1` to build the portable and source archives. Packaging also requires Python 3.9+ with the Rust toolchain documentation installed. See [third-party notices](THIRD_PARTY.md). The application source is [MIT licensed](LICENSE). NVIDIA and GeForce are trademarks of NVIDIA Corporation.

### Signing app updates

VectorPanel uses ECDSA P-256 with SHA-256. The signing tool uses the current Windows account's `VectorPanel.Release.v1` key. The repository and source ZIP contain only the public key at `assets/update-key.blob`. Normal builds and signature verification need no signing key. Keep access to the signing account. Changing keys requires a trusted manual upgrade for clients with the old key.

For a new version, bump both package versions, update the lock file, run the checks and package from the reviewed checkout. Review the five files and the SHA-256 shown by `tools\package.ps1`. Use the digest of that exact ZIP when signing. The examples use PowerShell from the repository root.

```powershell
$zip = '.\dist\VectorPanel-0.8.0-windows-x64.zip'
.\tools\sign-update.ps1 -Sign -Package $zip -ExpectedSha256 '<reviewed SHA-256>'
.\tools\test-sign-update.ps1 -Package $zip
cargo test --locked --bin vector-panel app_release::tests::verify_local_package -- --ignored --exact
```

To check a downloaded pair with a trusted copy of the public key, place the signature beside the ZIP and run `.\tools\sign-update.ps1 -Verify -Package $zip`. Keep the private key in the Windows key store. `-PublicKey` prints the account's public key. `-Initialize` is only for first-time key creation and refuses to overwrite an existing key.

Packaging and signing are local operations. When preparing a private GitHub release, keep the unchanged portable ZIP, its matching `.zip.sig` and the source ZIP together on the same stable `vX.Y.Z` release in `soyjxck/VectorPanel`. The updater ignores drafts and prereleases.
