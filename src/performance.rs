//! Local NVIDIA telemetry. Observation and the UI's confirmed writes are separate.
//! Nothing is applied at startup or saved as an automatic tuning profile.
pub mod frames;
pub mod ngx;
mod nvml;
pub mod system;
mod worker;

use anyhow::{Result, ensure};
use serde::Serialize;

pub use worker::{Monitor, Report};

#[derive(Clone, Debug, Serialize)]
#[cfg_attr(test, derive(Default))]
pub struct Sample {
    pub name: String,
    pub uuid: String,
    pub gpu_percent: Option<u32>,
    pub temperature_c: Option<u32>,
    pub power_mw: Option<u32>,
    pub graphics_mhz: Option<u32>,
    pub memory_mhz: Option<u32>,
    pub memory_used_bytes: Option<u64>,
    pub memory_total_bytes: Option<u64>,
    pub fan_percent: Vec<Option<u32>>,
    pub power_limit_mw: Option<u32>,
    pub power_range: Option<PowerRange>,
    pub automatic_fans: Option<bool>,
    /// A boost that VectorPanel could not end still holds fans at 100%.
    #[serde(skip)]
    pub boost_left: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct PowerRange {
    pub min_mw: u32,
    pub default_mw: u32,
    pub max_mw: u32,
}

impl PowerRange {
    fn valid(self) -> bool {
        self.min_mw > 0 && self.min_mw <= self.default_mw && self.default_mw <= self.max_mw
    }
}

/// NVIDIA documents power and fan writes as administrator only.
pub fn elevated() -> bool {
    use windows_sys::Win32::UI::Shell::IsUserAnAdmin;
    // SAFETY: IsUserAnAdmin checks the caller's effective token.
    static ELEVATED: std::sync::LazyLock<bool> =
        std::sync::LazyLock::new(|| unsafe { IsUserAnAdmin() } != 0);
    *ELEVATED
}

/// Read-only entry point, also suitable for reporting via CLI.
pub fn snapshot() -> Result<Vec<Sample>> {
    nvml::Driver::open()?.samples()
}

#[derive(Clone, Debug)]
pub struct Change {
    pub uuid: String,
    pub name: String,
    pub action: Action,
}

#[derive(Clone, Copy, Debug)]
pub enum Action {
    Power {
        previous: u32,
        target: u32,
        range: PowerRange,
    },
    Boost {
        fans: usize,
    },
    Automatic,
}

impl Change {
    pub fn new(sample: &Sample, action: Action) -> Self {
        Self {
            uuid: sample.uuid.clone(),
            name: sample.name.clone(),
            action,
        }
    }

    fn validate(&self, live: &Sample, undo: Option<u32>) -> Result<()> {
        ensure!(
            !self.uuid.is_empty() && self.uuid == live.uuid && self.name == live.name,
            "GPU changed. Review the selection again."
        );
        match self.action {
            Action::Power {
                previous,
                target,
                range,
            } => {
                ensure!(
                    range.valid()
                        && live.power_range == Some(range)
                        && live.power_limit_mw == Some(previous),
                    "The power limit or range changed. Review the current values."
                );
                ensure!(
                    (range.min_mw..=range.max_mw).contains(&target)
                        && (target <= range.default_mw || undo == Some(target))
                        && previous != target,
                    "Choose a different limit within the supported range."
                );
            }
            Action::Boost { fans } => {
                ensure!(
                    matches!(fans, 1..=16)
                        && live.fan_percent.len() == fans
                        && live.automatic_fans == Some(true),
                    "All fans need automatic control and a supported 100% target."
                );
            }
            Action::Automatic => {}
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Sample {
        Sample {
            name: "GeForce".into(),
            uuid: "GPU-1".into(),
            gpu_percent: Some(20),
            temperature_c: None,
            power_mw: None,
            graphics_mhz: None,
            memory_mhz: None,
            memory_used_bytes: None,
            memory_total_bytes: None,
            fan_percent: vec![Some(0), Some(30)],
            automatic_fans: Some(true),
            boost_left: false,
            power_limit_mw: Some(200_000),
            power_range: Some(PowerRange {
                min_mw: 120_000,
                default_mw: 210_000,
                max_mw: 250_000,
            }),
        }
    }

    #[test]
    fn power_changes_require_fresh_identity_constraints_and_original_value() {
        let mut s = sample();
        let power = |target| {
            Change::new(
                &s,
                Action::Power {
                    previous: 200_000,
                    target,
                    range: s.power_range.unwrap(),
                },
            )
        };
        assert!(power(210_000).validate(&s, None).is_ok());
        for target in [0, 119_999, 200_000, 210_001, 250_001] {
            assert!(power(target).validate(&s, None).is_err());
        }
        assert!(power(245_000).validate(&s, Some(245_000)).is_ok());
        assert!(power(250_001).validate(&s, Some(250_001)).is_err());
        let review = power(160_000);
        s.power_limit_mw = Some(201_000);
        assert!(review.validate(&s, None).is_err());
        s = sample();
        s.uuid = "GPU-2".into();
        assert!(review.validate(&s, None).is_err());
        s = sample();
        s.power_range = None;
        assert!(review.validate(&s, None).is_err());
    }

    #[test]
    fn fan_boost_respects_other_controllers_and_fan_count() {
        let mut s = sample();
        let review = Change::new(&s, Action::Boost { fans: 2 });
        assert!(review.validate(&s, None).is_ok());
        s.fan_percent.pop();
        assert!(review.validate(&s, None).is_err());
        s = sample();
        for state in [Some(false), None] {
            s.automatic_fans = state;
            assert!(review.validate(&s, None).is_err());
        }
    }

    #[test]
    #[ignore = "requires the installed NVIDIA driver and a GPU, reads sensors only"]
    fn read_only_live_sample() -> Result<()> {
        let boards = snapshot()?;
        assert!(!boards.is_empty());
        for board in boards {
            assert!(!board.name.is_empty() && !board.uuid.is_empty());
            println!(
                "{} | {:?} °C | {:?} mW | {:?} fans | {:?} cap",
                board.name,
                board.temperature_c,
                board.power_mw,
                board.fan_percent,
                board.power_range
            );
        }
        Ok(())
    }
}
