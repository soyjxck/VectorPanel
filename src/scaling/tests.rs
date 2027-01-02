use super::*;
const ID: &str = "ABC1234_03_07E8_53";
const OTHER: &str = "ABC1234_03_07E8_54";
const DRIVER: &str = "621.47";

// Synthetic byte fixtures exercise both layouts without touching a display
// or opening a writable registry key.
fn words(values: &[u32]) -> Vec<u8> {
    values.iter().flat_map(|v| v.to_le_bytes()).collect()
}
fn checked(values: &[u32]) -> Vec<u8> {
    let mut bytes = words(values);
    let sum: u32 = bytes.iter().map(|&v| u32::from(v)).sum();
    bytes.extend(sum.to_le_bytes());
    bytes
}
fn modern() -> Raw {
    let data = checked(&[0x1db, 32, 1, 51, 2, 10, 28]);
    let mut factors = checked(&[0x2db, 28, 13333, 13333, 0, 1]);
    factors.extend(checked(&[0x2db, 28, 20000, 20000, 0, 0]));
    for _ in 2..10 {
        factors.extend(checked(&[0x2db, 28, 0, 0, 0, 0]));
    }
    Raw {
        data,
        multipliers: Some(factors),
    }
}
fn classic() -> Raw {
    let mut data = words(&[1, 34, 1, 15000, 15000, 0]);
    data.resize(132, 0);
    Raw {
        data,
        multipliers: None,
    }
}

#[test]
fn reviewed_payload_is_bound_to_both_snapshots() -> Result<()> {
    let before = State::parse(ID, DRIVER, modern())?;
    let after = before.with_smoothness(67)?;
    let request = change::Change::new(&before, &after)?;
    let bytes = serde_json::to_string(&request)?;
    assert_eq!(change::Change::decode(&bytes)?.states()?, (before, after));
    let mut tampered: serde_json::Value = serde_json::from_str(&bytes)?;
    tampered["desired"]["data"][12] = 175.into();
    assert!(
        change::Change::decode(&tampered.to_string())?
            .states()
            .is_err()
    );
    Ok(())
}

#[test]
fn restrict_registry_target() {
    assert_eq!(path(ID).unwrap(), format!(r"{ROOT}\{ID}"));
    assert!(path("ABC12344294967295_03_07E8_53").is_ok());
    assert!(path("ABC12344294967296_03_07E8_53").is_err());
    assert!(path("ABC1234ffff_03_07E8_53").is_err());
    for invalid in [
        "",
        "..",
        r"ABC1234_03_07E8\53",
        "ABC1234_03_07E8_53\0",
        "ABC_03_07E8_53",
        "ABC1234_03_07E8_ZZ",
    ] {
        assert!(path(invalid).is_err());
    }
}

#[test]
fn modern_round_trip_preserves_driver_factor_table() -> Result<()> {
    let state = State::parse(ID, DRIVER, modern())?;
    assert!(!state.legacy());
    assert_eq!(state.smoothness(), 51);
    assert_eq!(
        state.factors(),
        [
            Factor {
                multiplier: 1.78,
                dl: true
            },
            Factor {
                multiplier: 4.,
                dl: false
            }
        ]
    );
    assert!(state.with_classic(&[2.25]).is_err());
    assert!(state.with_smoothness(101).is_err());
    for n in 0..=100 {
        let next = state.with_smoothness(n)?;
        assert_eq!(next.smoothness(), n);
        assert_eq!(state.raw.multipliers, next.raw.multipliers);
        assert_eq!(next.with_smoothness(51)?, state);
    }
    Ok(())
}

#[test]
fn classic_generation_uses_per_axis_units() -> Result<()> {
    let state = State::parse(ID, DRIVER, classic())?;
    assert!(state.legacy());
    assert_eq!(state.smoothness(), 34);
    assert_eq!(state.with_classic(&[2.25])?, state);
    let new = state.with_classic(CLASSIC)?.with_smoothness(88)?;
    assert_eq!(new.factors().len(), CLASSIC.len());
    assert!(new.factors().iter().all(|f| !f.dl));
    assert_eq!(new.smoothness(), 88);
    assert_eq!(&new.raw.data[36..48], &words(&[13333, 13333, 0]));
    assert_eq!(new.with_classic(&[])?.factors(), []);
    assert!(state.with_classic(&[2., 2.]).is_err());
    assert!(state.with_classic(&[f64::NAN]).is_err());
    assert!(state.with_classic(&[9.]).is_err());
    Ok(())
}

#[test]
fn accepts_reported_off_format_and_preserves_legacy_catalog() -> Result<()> {
    // Verified empty v2 slots and header checksums reported in
    // https://github.com/ledoge/novideo_srgb/issues/128
    let off = Raw {
        data: words(&[0x1db, 32, 0, 0, 0, 10, 28, 0x122]),
        multipliers: Some(words(&[0x2db, 28, 0, 0, 0, 0, 0xf9]).repeat(10)),
    };
    let disabled = State::parse(ID, DRIVER, off)?;
    assert!(disabled.factors().is_empty());
    let mut raw = classic();
    let mut lookup = words(&[0x1db, 24, 10954, 10954, 0, 0x2dc]);
    lookup.extend(words(&[0x1db, 24, 0, 0, 0, 0xf4]).repeat(9));
    raw.multipliers = Some(lookup);
    let state = State::parse(ID, DRIVER, raw)?;
    assert!(state.legacy());
    let updated = state.with_classic(&[1.20])?;
    assert_eq!(updated.raw.multipliers, state.raw.multipliers);
    assert!(compatible(&state, &State::parse(ID, DRIVER, classic())?).is_err());
    Ok(())
}

#[test]
fn reject_partial_unknown_and_damaged_records() {
    for mut raw in [classic(), modern()] {
        raw.data.pop();
        assert!(State::parse(ID, DRIVER, raw).is_err());
    }
    let mut raw = modern();
    raw.multipliers.as_mut().unwrap()[56..84].fill(0);
    assert!(State::parse(ID, DRIVER, raw).is_err());
    let mut raw = modern();
    raw.multipliers = None;
    assert!(State::parse(ID, DRIVER, raw).is_err());
    for i in 0..32 {
        let mut raw = modern();
        raw.data[i] ^= 1;
        assert!(State::parse(ID, DRIVER, raw).is_err());
    }
    for i in 0..280 {
        let mut raw = modern();
        raw.multipliers.as_mut().unwrap()[i] ^= 1;
        assert!(State::parse(ID, DRIVER, raw).is_err());
    }
    let mut raw = modern();
    raw.data = checked(&[0x1db, 32, 1, 31, 5, 10, 28]);
    assert!(State::parse(ID, DRIVER, raw).is_err());
    let mut raw = modern();
    raw.multipliers.as_mut().unwrap()[..28]
        .copy_from_slice(&checked(&[0x2db, 28, 17321, 17321, 0, 1]));
    assert!(State::parse(ID, DRIVER, raw).is_err());
}

#[test]
fn immutable_backups_are_isolated_by_monitor_version_and_format() -> Result<()> {
    let dir = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR"))?;
    let current = State::parse(ID, DRIVER, modern())?;
    let other = current.with_smoothness(81)?;
    save(dir.path(), &current, false)?;
    save(dir.path(), &other, true)?;
    fs::write(dir.path().join("scaling-broken.json"), b"not a capture")?;
    let saved = list(dir.path(), &current)?;
    assert_eq!(saved.len(), 2);
    assert!(saved.iter().any(|b| b.state == other && b.automatic));
    assert!(saved.iter().any(|b| b.state == current && !b.automatic));
    // The snapshot itself has nothing to restore.
    assert!(saved.iter().all(|b| b.restorable == (b.state != current)));
    for wrong in [
        State::parse(OTHER, DRIVER, modern())?,
        State::parse(ID, "601.00", modern())?,
        State::parse(ID, DRIVER, classic())?,
    ] {
        assert!(compatible(&current, &wrong).is_err());
        assert!(list(dir.path(), &wrong)?.is_empty());
    }
    Ok(())
}

#[test]
#[ignore = "reads active NVIDIA monitor scaling information when permitted"]
fn live_query_only() -> Result<()> {
    for monitor in supersampling::detect()? {
        if let Some(id) = monitor.edid {
            match read(&id) {
                Ok(state) => println!(
                    "{} active DSR records, {}% smoothness",
                    state.factors().len(),
                    state.smoothness()
                ),
                Err(error) => println!("NVIDIA scaling unavailable: {error:#}"),
            }
        }
    }
    Ok(())
}
fn empty_dl_table() -> Result<State> {
    State::parse(
        ID,
        DRIVER,
        Raw {
            data: words(&[0x1db, 32, 0, 0, 0, 10, 28, 0x122]),
            multipliers: Some(words(&[0x2db, 28, 0, 0, 0, 0, 0xf9]).repeat(10)),
        },
    )
}

const X178: DlFactors = DlFactors {
    x178: true,
    x225: false,
};
const X225: DlFactors = DlFactors {
    x178: false,
    x225: true,
};
const BOTH: DlFactors = DlFactors {
    x178: true,
    x225: true,
};

#[test]
fn dl_headers_match_published_single_and_double_exports() -> Result<()> {
    // Daemonjax's RTX 4070 Ti Super exports. These examples cover the header.
    // https://forums.guru3d.com/threads/info-dl-dsr-smoothness-registry-key.451533/
    let empty = empty_dl_table()?;
    for (selection, smoothness, count, checksum) in [
        (X225, 0, 1, 0x124),
        (X225, 33, 1, 0x145),
        (X225, 67, 1, 0x167),
        (X225, 100, 1, 0x188),
        (BOTH, 100, 2, 0x189),
    ] {
        let built = empty
            .with_smoothness(smoothness)?
            .with_dl_factors(selection)?;
        assert_eq!(
            built.raw.data,
            words(&[0x1db, 32, 1, smoothness, count, 10, 28, checksum])
        );
        assert_eq!(built.dl_factors(), Some(selection));
    }
    Ok(())
}

#[test]
fn generated_dl_pair_matches_all_312_driver_bytes() -> Result<()> {
    // Cross-checked against the 621.47 driver on a GeForce RTX 4090,
    // DLDSR 1.78x + 2.25x at 33%. The synthetic ID above is not a monitor ID
    // from that system. No monitor-specific backup data is used by the app.
    let empty = empty_dl_table()?;
    let both = empty.with_smoothness(33)?.with_dl_factors(BOTH)?;
    let mut expected = words(&[0x2db, 28, 13333, 13333, 0, 1, 0x18c]);
    expected.extend(words(&[0x2db, 28, 15000, 15000, 0, 1, 0x29e]));
    expected.extend(words(&[0x2db, 28, 0, 0, 0, 0, 0xf9]).repeat(8));
    assert_eq!(both.raw.multipliers.as_ref(), Some(&expected));
    assert_eq!(both.raw.data, words(&[0x1db, 32, 1, 33, 2, 10, 28, 0x146]));
    assert_eq!(both.with_dl_factors(X225)?.with_dl_factors(BOTH)?, both);
    Ok(())
}

#[test]
fn all_dl_transitions_preserve_smoothness_and_round_trip_through_the_writer() -> Result<()> {
    let selections = [DlFactors::default(), X178, X225, BOTH];
    for n in 0..=100 {
        let empty = empty_dl_table()?.with_smoothness(n)?;
        for from in selections {
            let before = empty.with_dl_factors(from)?;
            for to in selections {
                let after = before.with_dl_factors(to)?;
                assert_eq!(after.smoothness(), n);
                assert_eq!(after.dl_factors(), Some(to));
                assert_eq!(after.with_dl_factors(from)?, before);
                if from == to {
                    assert_eq!(after, before);
                    assert!(change::Change::new(&before, &after).is_err());
                    continue;
                }
                let json = serde_json::to_string(&change::Change::new(&before, &after)?)?;
                assert!(json.len() > 1024);
                let args = change::Change::decode(&json)?.service_args()?;
                assert!(args.iter().all(|arg| arg.encode_utf16().count() < 1024));
                let parts = args
                    .into_iter()
                    .map(std::ffi::OsString::from)
                    .collect::<Vec<_>>();
                let (a, b) = change::Change::from_service_args(&parts)?.states()?;
                assert_eq!(a, before);
                assert_eq!(b, after);
            }
        }
    }
    Ok(())
}

#[test]
fn direct_dl_edits_reject_unfamiliar_or_mixed_tables() -> Result<()> {
    for raw in [classic(), modern()] {
        let other = State::parse(ID, DRIVER, raw)?;
        assert!(other.dl_factors().is_none());
        assert!(other.with_dl_factors(X178).is_err());
    }
    let empty = empty_dl_table()?;
    let both = empty.with_smoothness(33)?.with_dl_factors(BOTH)?;
    let mut header = both.raw.clone();
    header.data = checked(&[0x1db, 32, 2, 33, 2, 10, 28]);
    let mut gap = both.raw.clone();
    gap.multipliers.as_mut().unwrap()[28..84].rotate_right(28);
    let mut reversed = both.raw.clone();
    reversed.multipliers.as_mut().unwrap()[..56].rotate_right(28);
    let mut variant = both.raw.clone();
    variant.multipliers.as_mut().unwrap()[..28]
        .copy_from_slice(&checked(&[0x2db, 28, 13334, 13334, 0, 1]));
    for raw in [header, gap, reversed, variant] {
        let unusual = State::parse(ID, DRIVER, raw)?;
        assert!(unusual.dl_factors().is_none());
        assert!(unusual.with_dl_factors(X178).is_err());
        assert!(registry::validate_change(&empty, &unusual).is_err());
        assert!(registry::validate_change(&unusual, &empty).is_err());
        registry::validate_change(&unusual, &unusual.with_smoothness(30)?)?;
    }
    Ok(())
}

#[test]
fn only_backups_that_apply_would_accept_are_restorable() -> Result<()> {
    let dir = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR"))?;
    let empty = empty_dl_table()?;
    let both = empty.with_smoothness(33)?.with_dl_factors(BOTH)?;
    let mut raw = both.raw.clone();
    raw.multipliers.as_mut().unwrap()[..56].rotate_right(28);
    let unusual = State::parse(ID, DRIVER, raw)?;
    let mixed = State::parse(ID, DRIVER, modern())?;
    for state in [&empty, &both, &unusual, &mixed] {
        save(dir.path(), state, false)?;
    }
    let restorable = |current: &State| -> Result<Vec<State>> {
        Ok(list(dir.path(), current)?
            .into_iter()
            .rev()
            .filter(|b| b.restorable)
            .map(|b| b.state)
            .collect())
    };
    // An unfamiliar DLDSR-only layout can't be exchanged for a known one.
    assert_eq!(restorable(&unusual)?, std::slice::from_ref(&mixed));
    assert_eq!(restorable(&both)?, [empty.clone(), mixed.clone()]);
    assert_eq!(restorable(&mixed)?, [empty, both, unusual]);
    Ok(())
}

#[test]
fn dl_selection_checks_the_attached_adapter_and_driver() {
    assert!(dl_candidate("NVIDIA GeForce RTX 4090", "621.47"));
    assert!(dl_candidate("NVIDIA GeForce RTX 2080 Ti", "511.23"));
    assert!(!dl_candidate("NVIDIA GeForce RTX 2080 Ti", "511.22"));
    assert!(!dl_candidate("NVIDIA GeForce GTX 1080 Ti", "621.47"));
    assert!(!dl_candidate("Intel(R) Graphics", "621.47"));
    assert!(!dl_candidate("NVIDIA GeForce RTX 4090", "unknown"));
}
