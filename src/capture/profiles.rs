//! Video presets follow exact executable paths. Audio consent is managed
//! separately and remains tied to the user's selected audio sources.
use super::{Codec, Options, window};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Quality {
    nvenc: bool,
    codec: Codec,
    #[serde(default)]
    hdr: bool,
    #[serde(default)]
    hdr_screenshots: bool,
    cursor: bool,
    max_height: u32,
    fps: u32,
    bitrate: u32,
    seconds: u32,
}
impl From<&Options> for Quality {
    fn from(value: &Options) -> Self {
        Self {
            nvenc: value.nvenc,
            codec: value.codec,
            hdr: value.hdr,
            hdr_screenshots: value.hdr_screenshots,
            cursor: value.cursor,
            max_height: value.max_height,
            fps: value.fps,
            bitrate: value.bitrate,
            seconds: value.seconds,
        }
    }
}

impl Quality {
    pub(super) fn valid(self) -> bool {
        matches!(self.fps, 30 | 60 | 120 | 240)
            && matches!(self.max_height, 0 | 720 | 1080 | 1440 | 2160)
            && (self.nvenc || self.codec == Codec::H264)
            && (matches!(self.seconds, 15 | 30)
                || ((60..=1200).contains(&self.seconds) && self.seconds.is_multiple_of(60)))
            && (5..=250).contains(&self.bitrate)
    }

    fn apply(self, options: &mut Options) {
        options.nvenc = self.nvenc;
        options.codec = self.codec;
        options.hdr = self.hdr;
        options.hdr_screenshots = self.hdr_screenshots;
        options.cursor = self.cursor;
        options.max_height = self.max_height;
        options.fps = self.fps;
        options.bitrate = self.bitrate;
        options.seconds = self.seconds;
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub struct GameProfile {
    pub quality: Quality,
    #[serde(default)]
    pub replay: bool,
    #[serde(default)]
    pub replay_mic: bool,
}

impl Options {
    pub fn selected_game(&self) -> Option<&str> {
        self.window.as_ref().filter(|_| self.window_only)?.image()
    }

    pub fn media_folder(&self) -> PathBuf {
        if self.game_folders
            && let Some(name) = self.selected_game().and_then(directory)
        {
            return self.folder.join("Games").join(name);
        }
        self.folder.clone()
    }

    pub fn restore_quality(&mut self) {
        if let Some(base) = self.base_quality.take() {
            base.apply(self);
        }
    }

    pub fn set_window(&mut self, selected: Option<window::Target>) {
        self.restore_quality();
        self.window_filter = None;
        self.window = selected;
        if self.window.is_some() {
            self.window_only = true;
        }
        if let Some(quality) = self
            .selected_game()
            .and_then(|key| self.profiles.get(key))
            .map(|p| p.quality)
        {
            self.base_quality = Some(Quality::from(&*self));
            quality.apply(self);
        }
    }

    pub fn remember_quality(&mut self, key: String) {
        let quality = Quality::from(&*self);
        self.base_quality.get_or_insert(quality);
        self.profiles.insert(
            key,
            GameProfile {
                quality,
                replay: false,
                replay_mic: false,
            },
        );
    }

    pub fn update_profile(&mut self) {
        if self.base_quality.is_some()
            && let Some(key) = self.selected_game().map(str::to_owned)
        {
            let quality = Quality::from(&*self);
            if let Some(profile) = self.profiles.get_mut(&key) {
                profile.quality = quality;
            }
        }
    }
}

fn directory(image: &str) -> Option<String> {
    let stem = Path::new(image).file_stem()?.to_str()?;
    let mut name = stem
        .chars()
        .take(64)
        .map(|c| {
            if c.is_alphanumeric() || " _-.".contains(c) {
                c
            } else {
                '_'
            }
        })
        .collect::<String>();
    name.truncate(name.trim_end_matches([' ', '.']).len());
    if name.is_empty() {
        return None;
    }
    let first = name.split('.').next()?.trim_end().to_ascii_uppercase();
    if matches!(first.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || ["COM", "LPT"].into_iter().any(|prefix| {
            first.strip_prefix(prefix).is_some_and(|suffix| {
                suffix.chars().count() == 1 && "0123456789¹²³".contains(suffix)
            })
        })
    {
        name.insert(0, '_');
    }
    Some(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_stay_below_games_and_avoid_dos_devices() {
        assert_eq!(
            directory(r"D:\Games\Comanche.exe").as_deref(),
            Some("Comanche")
        );
        assert_eq!(
            directory(r"D:\Games\éxample.test.exe").as_deref(),
            Some("éxample.test")
        );
        assert_eq!(
            directory(r"D:\Games\NUL.test.exe").as_deref(),
            Some("_NUL.test")
        );
        assert!(directory(r"D:\Games\...exe").is_none());
    }

    #[test]
    fn per_game_quality_cannot_enable_sources() {
        let mut options = Options::default();
        let quality = Quality::from(&Options {
            fps: 120,
            max_height: 1440,
            codec: Codec::Hevc,
            game_audio: true,
            system_audio: true,
            hdr: true,
            hdr_screenshots: true,
            mic: super::super::audio::Mic {
                enabled: true,
                ..Default::default()
            },
            ..Default::default()
        });
        options.base_quality = Some(Quality::from(&options));
        quality.apply(&mut options);
        assert_eq!(options.fps, 120);
        assert!(!options.mic.enabled && !options.game_audio && !options.system_audio);
        assert!(options.hdr && options.hdr_screenshots);
        options.restore_quality();
        assert_eq!(options.fps, 30);
        assert!(!options.hdr && !options.hdr_screenshots);
    }
    #[test]
    fn old_saved_game_profiles_remain_sdr() {
        let settings = r#"{"nvenc":true,"codec":"Hevc","cursor":false,"max_height":1440,"fps":60,"bitrate":25,"seconds":30}"#;
        let previous: Quality = serde_json::from_str(settings).unwrap();
        assert!(previous.valid());
        assert!(!previous.hdr && !previous.hdr_screenshots);
    }
}
