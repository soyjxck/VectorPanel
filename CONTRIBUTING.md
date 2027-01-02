# Contributing to VectorPanel

A small, reproducible example is often the fastest way to help. For a bug, include the exact steps, the result you expected and what happened instead. For a feature, describe the task you want to complete and where the current workflow falls short.

## Build on Windows

VectorPanel pins the [Hibiki GPUI fork](https://github.com/soyjxck/gpui/tree/v0.3.0-hibiki.1). The [desktop host](src/native.rs) manages the GPUI event loop, native windows and tray wakeups. The [shared controls](src/widgets) use GPUI's canvas, DirectWrite text and Direct3D 11 renderer. Keep page state and actions in [src/ui](src/ui). Test input and layout changes in both Liquid Glass and Classic, in light and dark mode, including at compact window sizes.

Use an x64 Windows machine with stable Rust for MSVC, Visual Studio Build Tools with **Desktop development with C++**, and a Windows SDK. Run these commands in PowerShell from the repository root.

```powershell
rustup show active-toolchain
rustup component add rustfmt clippy
cargo build --locked
```

The active toolchain should target `x86_64-pc-windows-msvc`. The build embeds the [DSR helper](src/scaling/service) without installing or starting a service. The [bundled game catalog](assets/game-settings.json.gz) is enough for a normal build. You can leave the signing key, FFmpeg and PresentMon out of your development setup.

To try the interactive app, run `cargo run --locked` as a standard user. It shares settings with installed copies under `%LOCALAPPDATA%\VectorPanel`. Use a separate Windows account for a clean profile. Driver and display changes may affect the whole machine.

## Find your starting point

| Task | Files | Focused check |
| --- | --- | --- |
| Add a game settings adapter | [File readers and writers](src/game_settings), [preset UI](src/ui/presets.rs) | `cargo test --locked --bin vector-panel game_settings::` |
| Adjust recommendations | [Optimizer](src/catalog/optimize.rs) | `cargo test --locked --bin vector-panel catalog::` |
| Change capture or replay | [Capture sessions](src/capture.rs), [segment handling](src/capture/replay.rs) | `cargo test --locked --bin vector-panel capture::` |
| Add a highlight event | [Event handling](src/ui/highlights.rs), [setup guide](docs/game-highlights.md) | `cargo test --locked --bin vector-panel ui::highlights::` |
| Change the CLI or MCP | [Tools](src/automation/tools.rs), [protocol tests](tests/automation.rs) | `cargo test --locked --test automation` |

For a new game, use a small synthetic settings file. Test the exact edit, preservation of unrelated settings and rejection of ambiguous inputs. For display changes, exercise confirmation, timeout and rollback with simulated driver responses first.

## Before opening a pull request

Run the normal checks from the root so the workspace includes the helper.

```powershell
cargo fmt --all --check
cargo clippy --workspace --locked --all-targets --all-features -- -D warnings
cargo test --workspace --locked
git diff --check
```

**Optional UI check.** Run `cargo run --locked --features ui-smoke-test` to capture dark and light modes for the style selected in **Settings → General → Appearance**. Liquid Glass captures go in `target/ui-smoke` and Classic captures in `target/ui-smoke/classic`. Each has a `light` subfolder. Set `$env:VECTOR_PANEL_COMPACT = '1'` to check the minimum window size. Remove that variable with `Remove-Item Env:VECTOR_PANEL_COMPACT` when finished. Run without the feature to return to the interactive app.

**Optional integration checks.** Use `cargo test --locked --bin vector-panel -- --ignored --list` to list skipped cases. Read each test's prerequisites before running it by its full name with `--ignored --exact`. Some use a real display, local game files, network services or test windows. For capture tests, choose a synthetic source and generated audio. Describe any hardware checks you skipped.

Keep each pull request focused on one change. Include the reason, the tests you ran and any hardware or driver requirements. If you add a dependency or redistribute an asset, review [third-party notices](THIRD_PARTY.md) and include its source and licence. Keep builds, media, signing material and personal settings out of the diff.

## Sharing diagnostics

Review screenshots and logs before posting. Crop to the affected control and remove account names, full paths, device serial numbers and unrelated game titles. For a settings issue, share only the smallest anonymised snippet that reproduces it. Keep credentials, driver backups and personal recordings private.
