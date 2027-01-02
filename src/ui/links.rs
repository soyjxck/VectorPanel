//! These operations belong to the vendor and Windows settings apps.
//! All destinations are fixed local URIs, never values from the program list.
use super::theme::*;
use crate::widgets::*;
use std::ptr::{null, null_mut};
use windows_sys::Win32::UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL};

fn open(target: &str) -> bool {
    let target = target.encode_utf16().chain([0]).collect::<Vec<_>>();
    // SAFETY: the string is NUL-terminated and lives through ShellExecuteW.
    let rc = unsafe {
        ShellExecuteW(
            null_mut(),
            null(),
            target.as_ptr(),
            null(),
            null(),
            SW_SHOWNORMAL,
        )
    };
    rc as isize > 32
}

pub(super) fn hdr() -> bool {
    open("ms-settings:display-advancedcolor")
}

pub fn show(ui: &mut Ui) {
    let id = ui.id().with("links-error");
    scroll(ui, "system-controls", |ui| {
        ui.label(note(
            "Use Layout for scaling, Adaptive Sync, SDR calibration and custom resolutions. Open the original controls below for additional settings.",
        ));
        ui.scope(|ui| {
            if let Some(e) = ui.data(|d| d.get_temp::<String>(id)) {
                status(ui, &e, Tone::Error);
            }
        });
        ui.add_space(6.);
        for (name, detail, uri) in [
            (
                "NVIDIA Control Panel",
                "Surround, PhysX, GPU selection and video colour.",
                r"shell:AppsFolder\NVIDIACorp.NVIDIAControlPanel_56jybvy8sckqj!NVIDIACorp.NVIDIAControlPanel",
            ),
            (
                "NVIDIA App",
                "DSR and DLDSR factors, RTX Video, filters and game optimisation.",
                r"shell:AppsFolder\com.nvidia.nvapp",
            ),
            (
                "Windows display",
                "Arrange multiple displays, change scale and choose a primary screen.",
                "ms-settings:display",
            ),
            (
                "HDR",
                "HDR, Auto HDR and SDR content brightness.",
                "ms-settings:display-advancedcolor",
            ),
            (
                "Graphics preferences",
                "Choose the GPU for an app and manage Windows graphics defaults.",
                "ms-settings:display-advancedgraphics",
            ),
            (
                "Digital audio",
                "Choose an HDMI or DisplayPort audio output.",
                "ms-settings:sound",
            ),
        ] {
            card(ui)
                .inner_margin(Margin::symmetric(20, 12))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.allocate_ui_with_layout(
                            vec2(ui.available_width() - 110., 42.),
                            Layout::top_down(Align::Min),
                            |ui| {
                                ui.label(heading(name, 15.));
                                ui.label(note(detail));
                            },
                        );
                        right(ui, |ui| {
                            if regular(ui, "Open  ↗").clicked() {
                                let success = open(uri);
                                ui.data_mut(|d| {
                                    if success {
                                        d.remove::<String>(id);
                                    } else {
                                        d.insert_temp(
                                            id,
                                            format!(
                                                "Could not open {name}. Check that it is installed."
                                            ),
                                        );
                                    }
                                });
                            }
                        });
                    });
                });
        }
    });
}
