//! Windows can ask the driver to republish its GDI modes. It cannot certify
//! that NVIDIA re-read its scaling table, selected DLDSR or changed the filter.
use crate::{
    display::Mode,
    scaling::{CLASSIC, Factor, State},
    supersampling::{self, Output},
};
use anyhow::{Context, Result, ensure};
use std::{thread, time::Duration};

mod windows;
pub(super) use windows::adapter_path;

type Size = (u32, u32);

#[derive(Clone)]
pub(super) struct Target {
    key: String,
    native: Size,
    desktop: Mode,
}

#[derive(Debug)]
pub(super) struct Report {
    pub output: Option<Box<Output>>,
    pub message: String,
    pub warning: bool,
    pub refresh_attempted: bool,
}

pub(super) fn dimensions(native: Size, area: f64) -> Size {
    // NVIDIA labels a 4:3 scale on each axis as 1.78× by area.
    let scale = if area == 1.78 { 4. / 3. } else { area.sqrt() };
    let pixels = |side| (f64::from(side) * scale).round() as u32;
    (pixels(native.0), pixels(native.1))
}

pub(super) fn listed(modes: &[Mode], (width, height): Size) -> Option<Mode> {
    modes
        .iter()
        .copied()
        .find(|m| m.width.abs_diff(width) <= 2 && m.height.abs_diff(height) <= 2)
}

// Switching DSR type or smoothness without changing the resolutions has no
// observable mode-list effect and should never trigger a display refresh.
pub(super) fn sizes_changed(before: &[Factor], after: &[Factor]) -> bool {
    before.len() != after.len()
        || before
            .iter()
            .any(|old| !after.iter().any(|new| new.multiplier == old.multiplier))
}

fn discrepancies(native: Size, modes: &[Mode], desired: &[Factor]) -> Vec<String> {
    // Check both additions and removals, including turning everything off.
    // A custom resolution can coincide with a standard factor, so describe
    // only what Windows lists. Other above-native sizes are unrelated.
    let mut differences = vec![];
    for &area in CLASSIC {
        let wanted = desired.iter().any(|f| f.multiplier == area);
        let size = dimensions(native, area);
        match (wanted, listed(modes, size)) {
            (true, None) => differences.push(format!("missing {} × {}", size.0, size.1)),
            (false, Some(mode)) => differences.push(format!("also listed {}", mode.resolution())),
            _ => {}
        }
    }
    differences
}

impl Target {
    pub(super) fn new(out: &Output) -> Self {
        Self {
            key: out.key.clone(),
            native: out.native,
            desktop: out.screen.current,
        }
    }

    pub(super) fn detect(&self, edid: &str) -> Result<Output> {
        // detect() resolves unique monitor/EDID pairs, excludes clones and
        // calls EnumDisplaySettingsExW from index zero, rebuilding the cache.
        let out = supersampling::detect()?
            .into_iter()
            .find(|out| out.key == self.key && out.edid.as_deref() == Some(edid))
            .context("The original display could not be identified.")?;
        ensure!(out.native == self.native, "The native resolution changed.");
        ensure!(
            out.screen.current == self.desktop,
            "The desktop mode changed."
        );
        Ok(out)
    }

    pub(super) fn after_save(&self, state: &State, refresh: bool) -> Report {
        let mut report = self.check(state);
        if !report.warning {
            return report;
        }
        // Only the approved write path (still holding the display lease)
        // reaches this branch. A recheck can never repeat the live request.
        // Require a known mismatch on the same native desktop. Never flash
        // displays for smoothness alone or a missing/ambiguous monitor.
        let attempt = (refresh
            && report.output.is_some()
            && (self.desktop.width, self.desktop.height) == self.native)
            .then(|| windows::reapply(&self.key));
        // Local 621.47 observations saw delayed mode publication. Retrying
        // the read is safe even if an attempted refresh was rejected.
        for delay in [300, 700, 1000, 1200] {
            thread::sleep(Duration::from_millis(delay));
            report = self.check(state);
            if !report.warning {
                break;
            }
        }
        if let Some(attempt) = attempt {
            report.refresh_attempted = true;
            match attempt {
                Ok(()) => report
                    .message
                    .insert_str(0, "Windows accepted the refresh. "),
                Err(e) => {
                    report
                        .message
                        .insert_str(0, &format!("Live refresh failed. {e:#} "));
                    report.warning = true;
                }
            }
        }
        report
    }

    pub(super) fn check(&self, state: &State) -> Report {
        self.compare(state.edid(), &state.factors())
    }

    fn compare(&self, edid: &str, desired: &[Factor]) -> Report {
        let out = match self.detect(edid) {
            Err(e) => {
                return Report {
                    output: None,
                    refresh_attempted: false,
                    message: format!(
                        "Mode verification pending. {e:#} Refresh displays and check the snapshot again."
                    ),
                    warning: true,
                };
            }
            // screens() appends the desktop even if mode index zero failed.
            // A lone desktop cannot prove any resolutions were removed.
            Ok(out) if out.screen.modes.len() <= 1 => {
                return Report {
                    output: None,
                    refresh_attempted: false,
                    message: "Windows returned an incomplete mode list. Check Windows modes again."
                        .into(),
                    warning: true,
                };
            }
            Ok(out) => out,
        };
        let differences = discrepancies(self.native, &out.modes, desired);
        let warning = !differences.is_empty();
        let message = if warning {
            format!(
                "Mode verification pending. Windows reports {}. Power the display off and on, \
                 then choose Check Windows modes. If needed, restart Windows and check again.",
                differences.join(", ")
            )
        } else {
            "Windows resolutions match the snapshot. Windows cannot confirm live smoothness \
             or distinguish DSR from DLDSR. If needed, power the display off and on."
                .into()
        };
        Report {
            output: Some(Box::new(out)),
            message,
            warning,
            refresh_attempted: false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const UHD: Size = (3840, 2160);
    const BOTH: [Factor; 2] = [
        Factor {
            multiplier: 1.78,
            dl: true,
        },
        Factor {
            multiplier: 2.25,
            dl: true,
        },
    ];

    fn mode(width: u32, height: u32) -> Mode {
        Mode {
            width,
            height,
            hz: 120,
            rotation: None,
        }
    }

    #[test]
    fn checks_all_selected_and_deselected_sizes() {
        let pair = [mode(5120, 2880), mode(5760, 3240)];
        assert!(discrepancies(UHD, &pair, &BOTH).is_empty());
        assert_eq!(discrepancies(UHD, &pair, &[]).len(), 2);
        assert_eq!(discrepancies(UHD, &pair[..1], &BOTH).len(), 1);
        assert_eq!(discrepancies(UHD, &pair[..1], &BOTH[1..]).len(), 2);
        assert!(discrepancies(UHD, &[mode(6400, 3600)], &[]).is_empty());
    }

    #[test]
    fn refresh_is_only_offered_for_different_resolutions() {
        let classic = Factor {
            dl: false,
            ..BOTH[0]
        };
        assert!(!sizes_changed(&BOTH, &BOTH));
        assert!(!sizes_changed(&BOTH, &[BOTH[1], classic]));
        assert!(sizes_changed(&BOTH, &[]));
        assert!(sizes_changed(&[], &BOTH));
        assert!(sizes_changed(&BOTH[..1], &BOTH[1..]));
    }

    #[test]
    fn classic_and_rotated_sizes_allow_alignment_but_require_both_axes() {
        let classic = [Factor {
            multiplier: 1.2,
            dl: false,
        }];
        assert!(discrepancies(UHD, &[mode(4206, 2366)], &classic).is_empty());
        assert_eq!(dimensions((2160, 3840), 1.78), (2880, 5120));
        assert!(listed(&[mode(5122, 2878)], (5120, 2880)).is_some());
        assert!(listed(&[mode(5120, 2884)], (5120, 2880)).is_none());
    }

    #[test]
    #[ignore = "read-only, requires an independent 4K NVIDIA output listing both DLDSR sizes"]
    fn windows_mode_pair() -> Result<()> {
        let outputs = supersampling::detect()?;
        let original = outputs
            .iter()
            .find(|out| out.native == UHD)
            .context("No 4K output")?;
        let target = Target::new(original);
        let edid = original.edid.as_deref().context("Missing unique EDID")?;
        let report = target.compare(edid, &BOTH);
        assert!(!report.warning, "{}", report.message);
        let out = report.output.context("Missing output")?;
        for factor in BOTH {
            let mode = listed(&out.modes, dimensions(out.native, factor.multiplier)).unwrap();
            println!(
                "{:.2}×  {}  {} Hz",
                factor.multiplier,
                mode.resolution(),
                mode.hz
            );
        }
        // Compare the same live listing with a hypothetical removal. No write.
        let pending = target.compare(edid, &BOTH[..1]);
        assert!(pending.warning && pending.message.contains("5760 × 3240"));
        assert!(target.compare("unmatched", &BOTH).output.is_none());
        Ok(())
    }
}
