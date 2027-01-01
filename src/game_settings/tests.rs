//! Only the last, ignored test opens installed game files. All commits use
//! synthetic INI files and backup directories under the project's target.
use super::*;
use crate::catalog;
use tempfile::TempDir;

const ORIGINAL: &str = "\u{feff}; Détails\r\n[Display]\r\nbEnableWetnessMaterials = 1 ; keep\r\niMaxAnisotropy=16\r\n[Other]\r\nbEnableWetnessMaterials=1\r\n";

fn settings() -> Vec<Setting> {
    [("Wetness", "Off"), ("Anisotropic Filtering", "4x")]
        .map(|(label, value)| Setting {
            label: label.into(),
            value: value.into(),
            why: String::new(),
            source: None,
            unavailable: false,
        })
        .into()
}

fn fixture() -> Result<TempDir> {
    let dir = tempfile::Builder::new()
        .prefix("game-fixture-")
        .tempdir_in(Path::new(env!("CARGO_MANIFEST_DIR")).join("target"))?;
    fs::write(dir.path().join("Fallout4Prefs.ini"), ORIGINAL)?;
    Ok(dir)
}

fn load(dir: &TempDir, rows: &[Setting]) -> Result<Config> {
    Config::load(
        "fallout-4",
        Target {
            path: dir.path().join("Fallout4Prefs.ini"),
            processes: &[],
        },
        dir.path().join("backups"),
        rows,
    )
}

#[test]
fn apply_and_restore_are_exact_and_both_backed_up() -> Result<()> {
    let dir = fixture()?;
    let rows = settings();
    let first = load(&dir, &rows)?;
    assert!(!first.can_restore());
    let review = first.review(&rows, &[true, false])?;
    assert!(!review.restoring);
    assert_eq!(
        review.changes,
        [("Wetness".into(), "On".into(), "Off".into())]
    );
    let expected = ORIGINAL.replace(" = 1 ;", " = 0 ;");
    assert_eq!(review.replacement, expected);
    assert_eq!(fs::read(first.path())?, ORIGINAL.as_bytes());
    assert!(!first.backup_dir().exists());
    let saved = first.commit(review)?;
    assert_eq!(saved.parent(), Some(first.backup_dir()));
    assert_eq!(fs::read(&saved)?, ORIGINAL.as_bytes());
    assert_eq!(fs::read(first.path())?, expected.as_bytes());

    let next = load(&dir, &rows)?;
    assert!(next.can_restore());
    assert!(!next.mappings[0].as_ref().unwrap().changed());
    assert!(next.mappings[1].as_ref().unwrap().changed());
    let restore = next.restore_review()?;
    assert!(restore.restoring);
    let undo = next.commit(restore)?;
    assert_ne!(saved, undo);
    assert_eq!(fs::read(&undo)?, expected.as_bytes());
    assert_eq!(fs::read(next.path())?, ORIGINAL.as_bytes());
    assert_eq!(fs::read(&saved)?, ORIGINAL.as_bytes());
    assert_eq!(load(&dir, &rows)?.restore_review()?.replacement, expected);
    Ok(())
}

#[test]
fn stale_preview_and_restore_cannot_overwrite_external_edits() -> Result<()> {
    let dir = fixture()?;
    let rows = settings();
    let initial = load(&dir, &rows)?;
    let stale = initial.review(&rows, &[true, false])?;
    fs::write(initial.path(), format!("{ORIGINAL}; changed elsewhere"))?;
    assert!(initial.commit(stale).is_err());
    assert!(!initial.backup_dir().exists());
    let current = load(&dir, &rows)?;
    assert!(
        current
            .commit(initial.review(&rows, &[true, false])?)
            .is_err()
    );
    assert!(!current.backup_dir().exists());
    current.commit(current.review(&rows, &[true, false])?)?;

    let changed = load(&dir, &rows)?;
    let undo = changed.restore_review()?;
    let external = format!("{}; unrelated change", changed.before);
    fs::write(changed.path(), &external)?;
    assert!(changed.commit(undo).is_err());
    assert_eq!(fs::read(changed.path())?, external.as_bytes());
    assert!(!load(&dir, &rows)?.can_restore());
    Ok(())
}

#[test]
fn unavailable_or_overlapping_changes_never_enter_a_preview() -> Result<()> {
    let dir = fixture()?;
    let mut rows = settings();
    rows[0].unavailable = true;
    let config = load(&dir, &rows)?;
    assert!(config.mappings[0].is_none());
    for selected in [&[true, false][..], &[false, false], &[true]] {
        assert!(config.review(&rows, selected).is_err());
    }
    let duplicates = vec![rows[1].clone(), rows[1].clone()];
    assert!(
        load(&dir, &duplicates)?
            .review(&duplicates, &[true, true])
            .is_err()
    );
    assert!(Config::open("unknown-game", &rows)?.is_none());
    assert!(!config.backup_dir().exists());
    assert_eq!(fs::read(config.path())?, ORIGINAL.as_bytes());
    Ok(())
}

#[test]
fn backup_failure_and_interrupted_replace_leave_original_in_place() -> Result<()> {
    let dir = fixture()?;
    let rows = settings();
    let first = load(&dir, &rows)?;
    // The backup location became unavailable after reading the configuration.
    fs::write(first.backup_dir(), b"occupied")?;
    assert!(first.commit(first.review(&rows, &[true, false])?).is_err());
    assert_eq!(fs::read(first.path())?, ORIGINAL.as_bytes());

    let other = fixture()?;
    let blocked = load(&other, &rows)?;
    // Let both verification reads succeed but deny the final rename.
    let guard = OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .open(blocked.path())?;
    assert!(
        blocked
            .commit(blocked.review(&rows, &[true, false])?)
            .is_err()
    );
    drop(guard);
    assert_eq!(fs::read(blocked.path())?, ORIGINAL.as_bytes());
    let files = fs::read_dir(blocked.backup_dir())?.collect::<std::io::Result<Vec<_>>>()?;
    assert_eq!(files.len(), 1);
    assert_eq!(fs::read(files[0].path())?, ORIGINAL.as_bytes());
    assert!(!load(&other, &rows)?.can_restore());
    Ok(())
}

#[test]
fn altered_or_missing_backups_cannot_be_restored() -> Result<()> {
    let dir = fixture()?;
    let rows = settings();
    let initial = load(&dir, &rows)?;
    let backup = initial.commit(initial.review(&rows, &[true, false])?)?;
    let config = load(&dir, &rows)?;
    fs::write(&backup, format!("{ORIGINAL}; modified"))?;
    assert!(config.restore_review().is_err());
    fs::remove_file(backup)?;
    assert!(config.restore_review().is_err());
    assert_eq!(fs::read(config.path())?, config.before.as_bytes());
    Ok(())
}

#[test]
#[ignore = "reads installed games and previews catalog changes in memory only"]
fn live_catalog_previews() -> Result<()> {
    let mut checked = 0;
    for game in catalog::games().iter().filter(|game| supports(&game.id)) {
        let id = game.id.as_str();
        if !target(id)?.context("Adapter missing")?.path.try_exists()? {
            continue;
        }
        checked += 1;
        let original = Config::open(id, &[])?.context("Adapter missing")?;
        let (mut profiles, mut options, mut mapped, mut changed) = (0, 0, 0, 0);
        let mut preview = |settings: &[Setting]| -> Result<()> {
            let config = Config::open(id, settings)?.context("Adapter missing")?;
            let selected = config
                .mappings
                .iter()
                .map(|v| v.as_ref().is_some_and(Mapping::changed))
                .collect::<Vec<_>>();
            let n = selected.iter().filter(|&&s| s).count();
            if n > 0 {
                let review = config.review(settings, &selected)?;
                assert_eq!(review.changes.len(), n);
                assert!(!review.restoring);
            }
            profiles += 1;
            options += settings.len();
            mapped += config.mappings.iter().flatten().count();
            changed += n;
            Ok(())
        };
        for p in &game.profiles {
            preview(&p.settings).with_context(|| format!("{id}, {}", p.name))?;
        }
        if let Some(nvidia) = &game.nvidia {
            for gpu in &nvidia.results {
                for mode in gpu.resolutions() {
                    preview(&nvidia.rows(gpu, mode))
                        .with_context(|| format!("{id}, {} {mode}", gpu.gpu))?;
                }
            }
        }
        if let Some(history) = &game.historical {
            for p in &history.profiles {
                preview(&p.settings).with_context(|| format!("{id}, {}", p.name))?;
            }
        }
        if !game.vendor_tips.is_empty() {
            preview(&game.vendor_tips)?;
        }
        ensure!(mapped > 0, "No supported settings for {id}");
        ensure!(
            fs::read(original.path())? == original.codec.encode(&original.before).as_ref(),
            "{id} settings changed concurrently"
        );
        println!(
            "{id} · {profiles} selections · {mapped}/{options} mapped · {changed} proposed differences"
        );
    }
    ensure!(checked > 0, "No supported game settings files found.");
    Ok(())
}
