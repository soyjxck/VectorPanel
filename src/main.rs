#![cfg_attr(not(feature = "ui-smoke-test"), windows_subsystem = "windows")]

mod app_install;
mod app_release;
mod art;
mod automation;
mod backups;
mod capture;
mod catalog;
mod color;
mod desktop;
mod display;
mod drivers;
mod filters;
mod game_modes;
mod game_overlay;
mod game_settings;
mod hardware;
mod installer;
mod layout;
mod library;
mod overlay_key;
mod performance;
mod preferences;
mod profiles;
mod running;
mod scaling;
mod screenshot;
mod startup;
mod supersampling;
mod tray;
mod ui;
mod updater;
mod video;

use eframe::egui;

const ICON: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/icon.rgba"));

fn main() -> eframe::Result {
    if let Some(code) = automation::command() {
        std::process::exit(code);
    }
    // A UAC helper must not start game observation, update checks or the UI.
    if let Some(exit_code) = scaling::handle_command() {
        std::process::exit(exit_code);
    }
    if let Some(exit_code) = app_install::handle_command() {
        std::process::exit(exit_code);
    }
    // Installer and driver helpers must always run their own command first.
    let argument = std::env::args_os().nth(1);
    let action = match argument.as_deref().and_then(|a| a.to_str()) {
        Some(app_install::SHOW_UPDATES) => tray::Action::Updates,
        Some("--settings") => tray::Action::Settings,
        _ => tray::Action::Open,
    };
    let at_login = argument.is_some_and(|a| a == startup::ARG);
    if !cfg!(feature = "ui-smoke-test") && tray::open_existing(action) {
        return Ok(());
    }
    let viewport = egui::ViewportBuilder::default()
        .with_title("VectorPanel")
        .with_active(!at_login)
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
        Box::new(move |cc| Ok(Box::new(ui::App::new(cc, action, at_login)))),
    )
}
