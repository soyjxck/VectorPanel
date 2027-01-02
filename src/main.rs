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
mod explorer;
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
mod settings;
mod startup;
mod supersampling;
mod tray;
mod ui;
mod updater;
mod video;

mod native;
mod widgets;

fn main() -> anyhow::Result<()> {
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
    if !cfg!(feature = "ui-smoke-test") && !tray::claim(action) {
        return Ok(());
    }
    native::run(
        "VectorPanel",
        [1096., 750.],
        [900., 620.],
        at_login,
        move |cc| ui::App::new(cc, action, at_login),
    )
}
