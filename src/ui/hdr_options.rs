use super::theme::*;
use crate::capture::{Options, hdr};
use crate::widgets;

pub(super) fn show(ui: &mut widgets::Ui, options: &mut Options) -> bool {
    let supported = hdr::supported(options);
    let mut changed = ui
        .add_enabled_ui(supported || options.hdr, |ui| {
            toggle(ui, &mut options.hdr, "HDR video (10-bit PQ)").changed()
        })
        .inner;
    if !supported {
        let help = if options.window_only {
            "HDR video requires NVENC HEVC or AV1."
        } else {
            "HDR video requires Desktop Duplication with NVENC HEVC or AV1."
        };
        if options.hdr {
            status(ui, help, Tone::Warning);
        } else {
            ui.label(note(help));
        }
    }
    changed |= toggle(
        ui,
        &mut options.hdr_screenshots,
        "HDR screenshots (16-bit PNG)",
    )
    .changed();
    if options.hdr || options.hdr_screenshots {
        let mode = if !options.window_only {
            "Enable Windows HDR on a display connected to the default GPU. HDR screenshots use Desktop Duplication."
        } else if options.window_filter.is_some_and(|look| look.expands_hdr()) {
            "Expands SDR to HDR for this window. Reapply the filter after selecting a new window or restarting. HDR capture otherwise requires Windows HDR."
        } else {
            "Enable HDR in Windows and the game. For SDR games, enable HDR expansion in Game filters and apply the filter to captures."
        };
        ui.label(note(mode));
        if options.window_only && options.hdr && options.fps > 60 {
            ui.label(note("FP16 window frames use twice the bandwidth of SDR. Try 30 or 60 FPS if frames are dropped."));
        }
        ui.label(note("Requires FFmpeg with FP16, Vulkan and libplacebo. HDR screenshots also need 16-bit PNG support. Photo edits use SDR."));
    }
    changed
}
