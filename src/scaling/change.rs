//! Data contract between the reviewer and the single-purpose DSR writer.
//! Only the display identifier, driver and two typed snapshots cross this
//! boundary. A service start argument is data, never a command or file path.
use super::{
    format::{Raw, State},
    registry,
};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};

pub(super) const SERVICE: &str = "VectorPanelDsrOnce";
const MAX_REQUEST: usize = 4096;
// SCM bounds each argument independently (SC_MAX_ARGUMENT_LENGTH = 1024).
// Use at most 500 ASCII characters per string, even with UTF-16 and its NUL.
// https://learn.microsoft.com/openspecs/windows_protocols/ms-scmr/15fcdce1-424a-4c99-9965-629f2cd53126
const PART: usize = 500;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Change {
    edid: String,
    driver: String,
    previous: Raw,
    desired: Raw,
}

impl Change {
    #[cfg(not(feature = "dsr-writer"))]
    pub(super) fn new(before: &State, after: &State) -> Result<Self> {
        registry::validate_change(before, after)?;
        Ok(Self {
            edid: before.edid().to_owned(),
            driver: before.driver.clone(),
            previous: before.raw.clone(),
            desired: after.raw.clone(),
        })
    }

    pub(super) fn states(&self) -> Result<(State, State)> {
        let before = State::parse(&self.edid, &self.driver, self.previous.clone())?;
        let after = State::parse(&self.edid, &self.driver, self.desired.clone())?;
        registry::validate_change(&before, &after)?;
        Ok((before, after))
    }

    #[cfg(any(not(feature = "dsr-writer"), test))]
    pub(super) fn service_args(&self) -> Result<Vec<String>> {
        let text = serde_json::to_string(self)?;
        ensure!(
            text.is_ascii() && text.len() <= MAX_REQUEST,
            "Invalid DSR service request"
        );
        text.as_bytes()
            .chunks(PART)
            .map(|bytes| Ok(std::str::from_utf8(bytes)?.to_owned()))
            .collect()
    }

    #[cfg(any(feature = "dsr-writer", test))]
    pub(super) fn from_service_args(args: &[std::ffi::OsString]) -> Result<Self> {
        ensure!(
            (1..=MAX_REQUEST.div_ceil(PART)).contains(&args.len()),
            "Invalid DSR argument count"
        );
        let mut text = String::with_capacity(MAX_REQUEST);
        for (index, arg) in args.iter().enumerate() {
            let part = arg
                .to_str()
                .ok_or_else(|| anyhow::anyhow!("Invalid DSR argument"))?;
            ensure!(
                !part.is_empty()
                    && part.is_ascii()
                    && part.len() <= PART
                    && (part.len() == PART || index + 1 == args.len())
                    && text.len() + part.len() <= MAX_REQUEST,
                "Invalid DSR argument length or encoding"
            );
            text.push_str(part);
        }
        let change = Self::decode(&text)?;
        ensure!(
            serde_json::to_string(&change)? == text,
            "Noncanonical DSR request"
        );
        Ok(change)
    }

    pub(super) fn decode(input: &str) -> Result<Self> {
        ensure!(
            input.len() <= MAX_REQUEST && input.is_ascii(),
            "Invalid DSR request size or encoding"
        );
        Ok(serde_json::from_str(input)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn service_transport_is_bounded_and_exact() -> Result<()> {
        use std::ffi::OsString;
        let raw = Raw {
            data: vec![255; 132],
            multipliers: Some(vec![255; 280]),
        };
        let change = Change {
            edid: "ABC12344294967295_03_07E8_53".into(),
            driver: "621.47".into(),
            previous: raw.clone(),
            desired: raw,
        };
        let mut args: Vec<OsString> = change.service_args()?.into_iter().map(Into::into).collect();
        assert!(args.len() > 1);
        assert!(args.iter().all(|arg| arg.len() <= PART));
        let decoded = Change::from_service_args(&args)?;
        assert_eq!(
            serde_json::to_string(&decoded)?,
            serde_json::to_string(&change)?
        );
        assert!(Change::from_service_args(&args[1..]).is_err());
        args.push("extra".into());
        assert!(Change::from_service_args(&args).is_err());
        for invalid in [
            vec![],
            vec!["".into()],
            vec!["x".repeat(PART + 1).into()],
            vec!["x".repeat(PART).into(); MAX_REQUEST.div_ceil(PART)],
            vec!["x".into(); MAX_REQUEST.div_ceil(PART) + 1],
            vec!["é".into()],
        ] {
            assert!(Change::from_service_args(&invalid).is_err());
        }
        Ok(())
    }

    #[test]
    fn reject_unexpected_fields_or_large_requests() {
        let mut text =
            r#"{"edid":"x","driver":"621.00","previous":{"data":[]},"desired":{"data":[]}}"#
                .to_string();
        assert!(Change::decode(&text).unwrap().states().is_err());
        text.insert_str(1, r#""path":"unexpected","#);
        assert!(Change::decode(&text).is_err());
        assert!(Change::decode(&" ".repeat(MAX_REQUEST + 1)).is_err());
    }
}
