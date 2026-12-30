//! Per-user app options. Existing fields in settings.json keep their original names.
use crate::library::Sources;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Options {
    pub close_to_tray: bool,
    pub minimize_to_tray: bool,
    pub start_in_tray: bool,
    pub notify_app: bool,
    pub notify_driver: bool,
    pub notify_downloads: bool,
    pub download_folder: Option<PathBuf>,
    pub sources: Sources,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            close_to_tray: true,
            minimize_to_tray: false,
            start_in_tray: false,
            notify_app: true,
            notify_driver: true,
            notify_downloads: true,
            download_folder: None,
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
        assert!(!options.notify_app && options.notify_driver && !options.start_in_tray);
        let options = Options {
            download_folder: Some(PathBuf::from(r"D:\Drivers\Écran")),
            ..options
        };
        let decoded: Options =
            serde_json::from_slice(&serde_json::to_vec(&options).unwrap()).unwrap();
        assert_eq!(decoded, options);
    }
}
