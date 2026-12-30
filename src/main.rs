#![cfg_attr(not(feature = "ui-smoke-test"), windows_subsystem = "windows")]

mod app_install;
mod app_release;
mod art;
mod backups;
mod catalog;
mod color;
mod desktop;
mod display;
mod drivers;
mod game_modes;
mod game_settings;
mod hardware;
mod installer;
mod library;
mod profiles;
mod running;
mod scaling;
mod supersampling;
mod ui;
mod updater;

use eframe::egui;

const ICON: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/icon.rgba"));

fn main() -> eframe::Result {
    // A UAC helper must not start game observation, update checks or the UI.
    if let Some(exit_code) = scaling::handle_command() {
        std::process::exit(exit_code);
    }
    if let Some(exit_code) = app_install::handle_command() {
        std::process::exit(exit_code);
    }
    let viewport = egui::ViewportBuilder::default()
        .with_title("VectorPanel")
        .with_inner_size([1096., 750.])
        .with_min_inner_size([900., 620.])
        .with_icon(egui::IconData {
            rgba: ICON.to_vec(),
            width: 64,
            height: 64,
        });
    #[cfg(feature = "ui-smoke-test")]
    let viewport = {
        let viewport = viewport.with_position([-5000., -5000.]).with_active(false);
        if std::env::var_os("VECTOR_PANEL_COMPACT").is_some() {
            viewport.with_inner_size([900., 620.])
        } else {
            viewport
        }
    };
    let options = eframe::NativeOptions {
        viewport,
        vsync: true,
        multisampling: 4,
        persist_window: false,
        ..Default::default()
    };
    eframe::run_native(
        "VectorPanel",
        options,
        Box::new(|cc| Ok(Box::new(ui::App::new(&cc.egui_ctx)))),
    )
}
