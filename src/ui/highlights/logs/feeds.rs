//! Folder-based readers for games that create new logs for each session.
//! https://hosting.zaonce.net/community/journal/v18/Journal_Manual_v18.pdf
//! https://wowcoach.gg/docs/combat-log/metadata-events
use super::*;
use std::fs;

const NO_LOG: &str = "No matching game log yet.";

#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::ui::highlights) enum Feed {
    Warcraft,
    Elite,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(in crate::ui::highlights) struct FeedSettings {
    enabled: bool,
    folder: Option<PathBuf>,
    bosses: bool,
    wipes: bool,
    keystones: bool,
    bounties: bool,
    pvp: bool,
    promotions: bool,
    deaths: bool,
}

impl Default for FeedSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            folder: None,
            bosses: true,
            wipes: false,
            keystones: true,
            bounties: false,
            pvp: true,
            promotions: true,
            deaths: false,
        }
    }
}

impl FeedSettings {
    fn show_controls(&mut self, ui: &mut Ui, kind: Feed, state: &Status, choice: &mut Choice) {
        if let Some(dir) = choice.take() {
            self.folder = Some(dir);
            self.enabled = false;
        }
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 7.;
        ui.horizontal_wrapped(|ui| {
            ui.label(heading(kind.name(), 18.));
            let (label, tone) = if !self.enabled {
                ("Off", Tone::Muted)
            } else {
                match state {
                    Status::Idle => ("Waiting for replay", Tone::Info),
                    Status::Unavailable(reason) if reason == NO_LOG => {
                        ("Waiting for a game log", Tone::Warning)
                    }
                    Status::Unavailable(_) => ("Log unavailable", Tone::Warning),
                    Status::Watching => ("Watching new events", Tone::Success),
                    Status::Stopped => ("Reader stopped", Tone::Error),
                }
            };
            badge(ui, label, tone);
        });
        if self.enabled
            && let Status::Unavailable(reason) = state
            && reason != NO_LOG
        {
            status(ui, reason, Tone::Warning);
        }
        ui.label(note(match kind{
            Feed::Warcraft=>"Enable /combatlog in game, then choose the Logs folder for your version of WoW. Boss events cover your group.",
            Feed::Elite=>"Select the Elite Dangerous journal folder under Saved Games → Frontier Developments. Only new journal events trigger clips."
        }));
        ui.horizontal_wrapped(|ui| match kind {
            Feed::Warcraft => {
                ui.checkbox(&mut self.bosses, "Boss kills");
                ui.checkbox(&mut self.keystones, "Keystone completions");
                ui.checkbox(&mut self.wipes, "Wipes");
            }
            Feed::Elite => {
                ui.checkbox(&mut self.pvp, "PvP kills");
                ui.checkbox(&mut self.promotions, "Rank promotions");
                ui.checkbox(&mut self.bounties, "Bounties");
                ui.checkbox(&mut self.deaths, "Deaths");
            }
        });
        if let Some(folder) = &self.folder {
            ui.label(note(folder.display().to_string()));
        }
        ui.horizontal_wrapped(|ui| {
            if choice.dialog.busy() {
                ui.disable();
            }
            if regular(ui, "Choose folder…").clicked()
                && !cfg!(any(test, feature = "ui-smoke-test"))
            {
                let dialog = move || {
                    let mut dialog = rfd::FileDialog::new()
                        .set_title(format!("Choose the {} log folder", kind.name()));
                    if kind == Feed::Elite
                        && let Some(home) = std::env::var_os("USERPROFILE")
                    {
                        dialog = dialog.set_directory(
                            PathBuf::from(home)
                                .join(r"Saved Games\Frontier Developments\Elite Dangerous"),
                        );
                    }
                    dialog.pick_folder()
                };
                choice.open(ui.ctx(), dialog, crate::capture::storage::check_directory);
            }
            if self.folder.is_some() && flat(ui, "Forget").clicked() {
                *self = FeedSettings::default();
                choice.error = None;
            }
        });
        if let Some(error) = &choice.error {
            status(ui, error, Tone::Error);
        }
        let ready = self.configured(kind);
        if !ready {
            self.enabled = false;
        }
        ui.add_enabled_ui(ready, |ui| {
            toggle(ui, &mut self.enabled, "Auto-save highlights")
        });
        if self.enabled {
            ui.label(note("Follows the newest matching log while replay runs. Clips use the selected capture source, including when another game has focus."));
        }
    }

    pub(super) fn configured(&self, kind: Feed) -> bool {
        self.folder
            .as_deref()
            .is_some_and(|p| p.is_absolute() && p.file_name().is_some())
            && match kind {
                Feed::Warcraft => self.bosses || self.keystones || self.wipes,
                Feed::Elite => self.bounties || self.pvp || self.promotions || self.deaths,
            }
    }
}

impl Feed {
    fn name(self) -> &'static str {
        match self {
            Self::Warcraft => "World of Warcraft",
            Self::Elite => "Elite Dangerous",
        }
    }
    fn accepts(self, path: &Path) -> bool {
        let Some(name) = path.file_name().and_then(|v| v.to_str()) else {
            return false;
        };
        let file = name.to_ascii_lowercase();
        match self {
            Self::Warcraft => {
                file == "wowcombatlog.txt"
                    || file.starts_with("wowcombatlog-") && file.ends_with(".txt")
            }
            Self::Elite => file.starts_with("journal.") && file.ends_with(".log"),
        }
    }
    pub(super) fn latest(self, opts: &FeedSettings) -> Result<PathBuf> {
        let folder = opts
            .folder
            .as_ref()
            .context("Choose a game folder first.")?;
        crate::capture::storage::check_directory(folder)?;
        fs::read_dir(folder)?
            .take(8192)
            .flatten()
            .filter_map(|entry| {
                let path = entry.path();
                if !self.accepts(&path) {
                    return None;
                }
                let meta = entry.metadata().ok()?;
                if !meta.is_file() || meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
                    return None;
                }
                Some((meta.last_write_time(), path))
            })
            .max()
            .map(|(_, path)| path)
            .context(NO_LOG)
    }
    pub(super) fn event(self, opts: &FeedSettings, line: &str) -> Option<Moment> {
        match self {
            Self::Warcraft => warcraft(opts, line),
            Self::Elite => {
                let entry = serde_json::from_str::<serde_json::Value>(line).ok()?;
                chrono::DateTime::parse_from_rfc3339(entry["timestamp"].as_str()?).ok()?;
                match entry["event"].as_str()? {
                    "PVPKill" if opts.pvp => Some(Moment::ElitePvp),
                    "Promotion" if opts.promotions => Some(Moment::ElitePromotion),
                    "Bounty" if opts.bounties => Some(Moment::EliteBounty),
                    "Died" if opts.deaths => Some(Moment::EliteDeath),
                    _ => None,
                }
            }
        }
    }
}

fn warcraft(opts: &FeedSettings, line: &str) -> Option<Moment> {
    if !line.contains("ENCOUNTER_END,") && !line.contains("CHALLENGE_MODE_END,") {
        return None;
    }
    let (stamp, event) = line.split_once("  ").or_else(|| line.split_once('\t'))?;
    if !stamp.contains('/')
        || !stamp.contains(':')
        || !stamp
            .bytes()
            .all(|b| b.is_ascii_digit() || b"/:.-+ ".contains(&b))
    {
        return None;
    }
    // Quoted encounter names can contain commas. Ignore unrelated combat rows.
    let mut reader = csv::ReaderBuilder::new()
        .has_headers(false)
        .from_reader(event.as_bytes());
    let record = reader.records().next()?.ok()?;
    record.get(1)?.parse::<u32>().ok()?;
    match record.get(0)? {
        "ENCOUNTER_END" => match record.get(5)? {
            "1" if opts.bosses => Some(Moment::WowBoss),
            "0" if opts.wipes => Some(Moment::WowWipe),
            _ => None,
        },
        "CHALLENGE_MODE_END"
            if opts.keystones
                && record.get(2)? == "1"
                && record.get(3)?.parse::<u32>().ok()? > 0 =>
        {
            Some(Moment::WowKeystone)
        }
        _ => None,
    }
}

impl Watcher {
    pub(in crate::ui::highlights) fn feed(kind: Feed, options: FeedSettings) -> Self {
        Self::new(Profile {
            enabled: options.enabled,
            feed: Some((kind, options)),
            ..Default::default()
        })
    }
    pub(in crate::ui::highlights) fn feed_settings(&self) -> FeedSettings {
        self.profile.feed.as_ref().expect("folder reader").1.clone()
    }
    pub(in crate::ui::highlights) fn show_feed(&mut self, ui: &mut Ui) -> bool {
        let Some((kind, opts)) = self.profile.feed.as_mut() else {
            return false;
        };
        let kind = *kind;
        let previous = opts.clone();
        ui.push_id(kind.name(), |ui| {
            card(ui).show(ui, |ui| {
                opts.show_controls(ui, kind, &self.status, &mut self.choice);
            });
        });
        self.profile.enabled = opts.enabled;
        *opts != previous
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    #[test]
    fn kill_and_wipe_differ_and_abandoned_keys_are_skipped() {
        let mut opts = FeedSettings::default();
        let parse =
            |o: &FeedSettings, row: &str| warcraft(o, &format!("1/25/2026 21:16:42.123-5  {row}"));
        assert_eq!(
            parse(&opts, r#"ENCOUNTER_END,123,"Hero, the Great",16,20,1,1"#),
            Some(Moment::WowBoss)
        );
        assert_eq!(parse(&opts, "ENCOUNTER_END,123,Hero,16,20,0"), None);
        opts.wipes = true;
        assert_eq!(
            parse(&opts, "ENCOUNTER_END,123,Hero,16,20,0"),
            Some(Moment::WowWipe)
        );
        assert_eq!(parse(&opts, "CHALLENGE_MODE_END,1,0,0,0"), None);
        assert_eq!(
            parse(&opts, "CHALLENGE_MODE_END,1,1,12,200000"),
            Some(Moment::WowKeystone)
        );
        assert_eq!(
            parse(&opts, "CHAT_MSG,ENCOUNTER_END,123,Hero,16,20,1"),
            None
        );
        assert_eq!(parse(&opts, "ENCOUNTER_END,broken"), None);
    }
    #[test]
    fn journal_is_opt_in_and_strictly_structured() {
        let opts = FeedSettings::default();
        assert!(!opts.enabled);
        let parse = |s| Feed::Elite.event(&opts, s);
        assert_eq!(
            parse(r#"{"timestamp":"2026-01-01T00:00:00Z","event":"PVPKill","Victim":"NPC"}"#),
            Some(Moment::ElitePvp)
        );
        assert_eq!(
            parse(
                r#"{"timestamp":"2026-01-01T00:00:00Z","event":"ReceiveText","Message":"Promotion"}"#
            ),
            None
        );
        assert_eq!(parse(r#"{"event":"Promotion"}"#), None);
        assert_eq!(
            parse(r#"{"timestamp":"2026-01-01T00:00:00Z","event":"Died"}"#),
            None
        );
    }
    #[test]
    fn rotates_to_next_journal_without_replaying_its_existing_lines() {
        let dir = tempfile::tempdir().unwrap();
        let options = FeedSettings {
            folder: Some(dir.path().into()),
            enabled: true,
            ..Default::default()
        };
        let watcher = Watcher::feed(Feed::Elite, options);
        let mut cursor = Cursor::default();
        let line = b"{\"timestamp\":\"2026-01-01T00:00:00Z\",\"event\":\"Promotion\"}\n";
        fs::write(dir.path().join("Other.log"), line).unwrap();
        let none = Feed::Elite.latest(&watcher.feed_settings()).unwrap_err();
        assert_eq!(format!("{none:#}"), NO_LOG);
        let first = dir.path().join("Journal.01.log");
        let second = dir.path().join("Journal.02.log");
        let t = Instant::now();
        fs::write(first, line).unwrap();
        assert_eq!(cursor.poll(&watcher.profile, t).unwrap(), None);
        fs::write(&second, line).unwrap();
        assert_eq!(
            cursor
                .poll(&watcher.profile, t + Duration::from_secs(2))
                .unwrap(),
            None
        );
        File::options()
            .append(true)
            .open(&second)
            .unwrap()
            .write_all(line)
            .unwrap();
        assert_eq!(
            cursor
                .poll(&watcher.profile, t + Duration::from_secs(3))
                .unwrap(),
            Some(Moment::ElitePromotion)
        );
        assert_eq!(
            cursor
                .poll(&watcher.profile, t + Duration::from_secs(4))
                .unwrap(),
            None
        );
    }
}
