//! Narrow registry interface shared by the desktop reader and the DSR writer.
//! The caller verifies the active display, driver, backup and user approval.
//! No caller supplies a registry path, value name or registry type.
use super::format::{Raw, State};
use anyhow::{Context, Result, ensure};
use windows_registry::{Key, LOCAL_MACHINE, Type};
use windows_result::HRESULT;
use windows_sys::Win32::{Foundation::ERROR_FILE_NOT_FOUND, System::Registry::KEY_QUERY_VALUE};

pub(super) const ROOT: &str = r"SYSTEM\CurrentControlSet\Services\nvlddmkm\State\DisplayDatabase";
const DATA: &str = "SmoothScalingData";
const MULTIPLIERS: &str = "SmoothScalingMultiplierData";

/// Accept only the single EDID-derived key component produced by the detector.
pub(super) fn path(edid: &str) -> Result<String> {
    fn hex(field: &str, width: usize) -> bool {
        field.len() == width
            && field
                .bytes()
                .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_lowercase())
    }
    let mut parts = edid.split('_');
    let id = parts.next().unwrap_or_default();
    let (week, year, checksum) = (
        parts.next().unwrap_or_default(),
        parts.next().unwrap_or_default(),
        parts.next().unwrap_or_default(),
    );
    ensure!(
        id.is_ascii()
            && (7..=17).contains(&id.len())
            && id[..3].bytes().all(|b| b.is_ascii_uppercase())
            && hex(&id[3..7], 4)
            && (id.len() == 7
                || (!id[7..].starts_with('0')
                    && id[7..].bytes().all(|b| b.is_ascii_digit())
                    && id[7..].parse::<u32>().is_ok()))
            && hex(week, 2)
            && hex(year, 4)
            && hex(checksum, 2)
            && parts.next().is_none(),
        "Unknown NVIDIA monitor identifier"
    );
    Ok(format!(r"{ROOT}\{edid}"))
}

fn read_pair(key: &Key, edid: &str, driver: &str) -> Result<State> {
    let data = key
        .get_value(DATA)
        .context("No readable NVIDIA DSR data on this monitor")?;
    ensure!(
        data.ty() == Type::Bytes,
        "Unexpected NVIDIA scaling value type"
    );
    let multipliers = match key.get_value(MULTIPLIERS) {
        Ok(v) => {
            ensure!(
                v.ty() == Type::Bytes,
                "Unexpected NVIDIA multiplier value type"
            );
            Some(v.to_vec())
        }
        // Only legacy displays can omit the table. Propagate any other
        // failure, including access denied, instead of guessing its contents.
        Err(e) if e.code() == HRESULT::from_win32(ERROR_FILE_NOT_FOUND) => None,
        Err(e) => return Err(e).context("Could not read the NVIDIA DSR factor table"),
    };
    State::parse(
        edid,
        driver,
        Raw {
            data: data.to_vec(),
            multipliers,
        },
    )
}

pub(super) fn read(edid: &str, driver: &str) -> Result<State> {
    let key = LOCAL_MACHINE
        .options()
        .access(KEY_QUERY_VALUE)
        .open(path(edid)?)
        .context("Windows cannot read this monitor's NVIDIA scaling key")?;
    read_pair(&key, edid, driver)
}

pub(super) fn compatible(current: &State, desired: &State) -> Result<()> {
    ensure!(
        current.edid() == desired.edid(),
        "Different monitor in DSR backup"
    );
    ensure!(
        current.driver == desired.driver,
        "Different NVIDIA driver in DSR backup"
    );
    ensure!(
        current.legacy() == desired.legacy()
            && (!current.legacy() || current.raw.multipliers == desired.raw.multipliers),
        "Incompatible DSR format in backup"
    );
    Ok(())
}

/// Re-parse the exact bytes to be written. A stale or forged summary must
/// never describe a different change from the one the driver will receive.
pub(super) fn validate_change(current: &State, desired: &State) -> Result<()> {
    compatible(current, desired)?;
    path(current.edid())?;
    ensure!(
        current
            .driver
            .split_once('.')
            .is_some_and(|(major, minor)| {
                (1..=8).contains(&major.len())
                    && major.bytes().all(|b| b.is_ascii_digit())
                    && minor.len() == 2
                    && minor.bytes().all(|b| b.is_ascii_digit())
            }),
        "Invalid NVIDIA driver version"
    );
    for state in [current, desired] {
        ensure!(
            State::parse(state.edid(), &state.driver, state.raw.clone())? == *state,
            "DSR data differs from the reviewed settings"
        );
    }
    if current.factors() == desired.factors() {
        ensure!(
            current.smoothness() != desired.smoothness(),
            "No scaling changes selected"
        );
        // A smoothness-only edit cannot also change table layout or flags.
        ensure!(
            current.with_smoothness(desired.smoothness())? == *desired,
            "Unexpected extra data in a smoothness change"
        );
    } else if current.dl_only() && desired.dl_only() {
        // Recreate the requested factor table independently in the desktop,
        // administrator and SYSTEM processes before accepting these bytes.
        let factors = desired
            .dl_factors()
            .context("Unsupported DLDSR factor layout")?;
        let expected = current
            .with_dl_factors(factors)?
            .with_smoothness(desired.smoothness())?;
        ensure!(expected == *desired, "Unexpected data in a DLDSR change");
    }
    Ok(())
}

// Use the same compare, stage and verify sequence in the worker and
// in-memory tests. A failed step never reaches Transaction::commit.
#[cfg(feature = "dsr-writer")]
fn stage_change(
    current: &State,
    desired: &State,
    read_back: impl Fn() -> Result<State>,
    mut stage: impl FnMut(&'static str, &[u8]) -> Result<()>,
) -> Result<()> {
    ensure!(
        read_back()? == *current,
        "NVIDIA scaling changed. Refresh before applying."
    );
    if desired.raw.multipliers != current.raw.multipliers {
        // Validation requires legacy catalogues to match byte-for-byte.
        let table = desired
            .raw
            .multipliers
            .as_deref()
            .context("Missing multiplier data")?;
        stage(MULTIPLIERS, table)?;
    }
    if current.raw.data != desired.raw.data {
        stage(DATA, &desired.raw.data)?;
    }
    ensure!(
        read_back()? == *desired,
        "Windows did not stage the requested scaling values"
    );
    Ok(())
}

/// The service is the sole build allowed to write either field. Opening
/// existing keys keeps both creation and access-control rights out of scope.
#[cfg(feature = "dsr-writer")]
pub(super) fn commit(current: &State, desired: &State) -> Result<()> {
    use windows_registry::Transaction;
    use windows_sys::Win32::System::Registry::KEY_SET_VALUE;

    validate_change(current, desired)?;
    let transaction =
        Transaction::new().context("Windows registry transactions are unavailable")?;
    {
        let key = LOCAL_MACHINE
            .options()
            .transaction(&transaction)
            .access(KEY_QUERY_VALUE | KEY_SET_VALUE)
            .open(path(current.edid())?)
            .context("Could not open the NVIDIA scaling key for writing")?;
        stage_change(
            current,
            desired,
            || read_pair(&key, current.edid(), &current.driver),
            |field, bytes| {
                key.set_bytes(field, Type::Bytes, bytes)
                    .context("Could not stage the NVIDIA scaling data")
            },
        )?;
    }
    // All failures before this point drop the transaction and roll it back.
    transaction
        .commit()
        .context("Windows could not commit DSR settings")?;
    ensure!(
        read(current.edid(), &current.driver)
            .context("DSR was written but could not be reloaded")?
            == *desired,
        "DSR was written but changed again. Refresh before using the backup."
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: &str = "ABC1234_03_07E8_53";
    const DRIVER: &str = "621.47";

    fn legacy(id: &str, driver: &str) -> Result<State> {
        let mut data = vec![0; 132];
        data[0] = 1;
        State::parse(
            id,
            driver,
            Raw {
                data,
                multipliers: None,
            },
        )
    }

    fn modern(enabled: bool) -> Result<State> {
        fn record(words: &[u32]) -> Vec<u8> {
            let mut bytes: Vec<_> = words.iter().flat_map(|v| v.to_le_bytes()).collect();
            let sum: u32 = bytes.iter().map(|&v| u32::from(v)).sum();
            bytes.extend(sum.to_le_bytes());
            bytes
        }
        let count = u32::from(enabled);
        let data = record(&[0x1db, 32, count, 33, count, 10, 28]);
        let empty = record(&[0x2db, 28, 0, 0, 0, 0]);
        let mut table = empty.repeat(10);
        if enabled {
            table[..28].copy_from_slice(&record(&[0x2db, 28, 15000, 15000, 0, 1]));
        }
        State::parse(
            ID,
            DRIVER,
            Raw {
                data,
                multipliers: Some(table),
            },
        )
    }

    #[cfg(feature = "dsr-writer")]
    #[test]
    fn stage_only_changed_fields_and_check_readback() -> Result<()> {
        use std::cell::RefCell;
        let off = modern(false)?;
        let on = modern(true)?;
        let edit = on.with_smoothness(67)?;
        for (old, new, expected) in [
            (&off, &on, vec![MULTIPLIERS, DATA]),
            (&on, &edit, vec![DATA]),
            (&on, &off, vec![MULTIPLIERS, DATA]),
        ] {
            validate_change(old, new)?;
            let pending = RefCell::new(old.raw.clone());
            let mut fields = vec![];
            stage_change(
                old,
                new,
                || State::parse(ID, DRIVER, pending.borrow().clone()),
                |field, bytes| {
                    match field {
                        MULTIPLIERS => pending.borrow_mut().multipliers = Some(bytes.to_vec()),
                        DATA => pending.borrow_mut().data = bytes.to_vec(),
                        _ => panic!("unexpected value name"),
                    }
                    fields.push(field);
                    Ok(())
                },
            )?;
            assert_eq!(fields, expected);
            assert_eq!(pending.into_inner(), new.raw);
        }
        Ok(())
    }

    #[cfg(feature = "dsr-writer")]
    #[test]
    fn abort_on_stale_input_incomplete_stage_or_readback_mismatch() -> Result<()> {
        let before = modern(false)?;
        let new = modern(true)?;
        assert!(
            stage_change(
                &before,
                &new,
                || Ok(new.clone()),
                |_, _| panic!("stale input")
            )
            .is_err()
        );
        let mut fields = vec![];
        let partial = stage_change(
            &before,
            &new,
            || Ok(before.clone()),
            |field, _| {
                fields.push(field);
                ensure!(field != DATA, "injected second-field failure");
                Ok(())
            },
        );
        assert!(partial.is_err());
        assert_eq!(fields, [MULTIPLIERS, DATA]);
        assert!(stage_change(&before, &new, || Ok(before.clone()), |_, _| Ok(())).is_err());
        Ok(())
    }

    #[test]
    fn accept_reviewed_edits_and_complete_captures() -> Result<()> {
        let old = legacy(ID, DRIVER)?;
        validate_change(&old, &old.with_classic(&[1.78, 4.0])?)?;
        let off = modern(false)?;
        let on = modern(true)?;
        validate_change(&off, &on)?;
        validate_change(&on, &off)?;
        validate_change(&on, &on.with_smoothness(80)?)?;
        Ok(())
    }

    #[test]
    fn reject_invalid_or_incompatible_targets_before_opening_a_key() -> Result<()> {
        let current = legacy(ID, DRIVER)?;
        assert!(validate_change(&current, &current).is_err());
        for other in [
            legacy("ABC1234_03_07E8_54", DRIVER)?,
            legacy(ID, "600.00")?,
            modern(true)?,
        ] {
            assert!(validate_change(&current, &other.with_smoothness(40)?).is_err());
        }
        for invalid in [
            legacy(r"ABC1234_03_07E8_53\Other", DRIVER)?,
            legacy("ABC1234001_03_07E8_53", DRIVER)?,
            legacy(ID, "")?,
        ] {
            assert!(validate_change(&invalid, &invalid.with_smoothness(50)?).is_err());
        }
        Ok(())
    }

    #[test]
    fn reject_unreviewed_data_even_if_bytes_validate() -> Result<()> {
        let state = modern(true)?;
        let mut edited = state.with_smoothness(95)?;
        edited.raw = modern(false)?.raw;
        assert!(validate_change(&state, &edited).is_err());
        let mut raw = state.with_smoothness(95)?.raw;
        raw.multipliers.as_mut().unwrap()[..56].rotate_left(28);
        let moved_slot = State::parse(ID, DRIVER, raw)?;
        assert_eq!(state.factors(), moved_slot.factors());
        assert!(validate_change(&state, &moved_slot).is_err());
        Ok(())
    }
}
