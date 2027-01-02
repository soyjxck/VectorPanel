//! Per-user app options. Existing fields in settings.json keep their original names.
use crate::library::Sources;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Options {
    pub liquid_glass: bool,
    pub alt_z: bool,
    pub game_overlay: bool,
    pub overlay_games: crate::game_overlay::policy::Catalog,
    pub capture_indicator: bool,
    pub capture_notifications: bool,
    pub hide_overlay_in_captures: bool,
    pub close_to_tray: bool,
    pub minimize_to_tray: bool,
    pub start_in_tray: bool,
    pub notify_app: bool,
    pub notify_driver: bool,
    pub notify_downloads: bool,
    pub download_folder: Option<PathBuf>,
    /// The adapter chosen for driver updates, by name.
    pub driver_gpu: Option<String>,
    pub rustcap: Option<PathBuf>,
    pub rustburner: Option<PathBuf>,
    pub assistant_model: String,
    pub sources: Sources,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            liquid_glass: true,
            alt_z: false,
            game_overlay: false,
            overlay_games: Default::default(),
            capture_indicator: false,
            capture_notifications: true,
            hide_overlay_in_captures: false,
            close_to_tray: true,
            minimize_to_tray: false,
            start_in_tray: false,
            notify_app: true,
            notify_driver: true,
            notify_downloads: true,
            download_folder: None,
            driver_gpu: None,
            rustcap: None,
            rustburner: None,
            assistant_model: String::new(),
            sources: Sources::default(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn partial_settings_keep_defaults_and_roundtrip_unicode_paths() {
        let options: Options =
            serde_json::from_str(r#"{"minimize_to_tray":true,"notify_app":false}"#).unwrap();
        assert!(options.minimize_to_tray && options.close_to_tray);
        assert!(options.liquid_glass);
        assert!(!options.game_overlay);
        assert!(!options.notify_app && options.notify_driver && !options.start_in_tray);
        let options = Options {
            game_overlay: true,
            download_folder: Some(PathBuf::from(r"D:\Drivers\Écran")),
            ..options
        };
        let decoded: Options =
            serde_json::from_slice(&serde_json::to_vec(&options).unwrap()).unwrap();
        assert_eq!(decoded, options);
    }
}
