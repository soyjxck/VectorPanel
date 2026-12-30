//! The two NVIDIA registry layouts are distinct. In particular a v1
//! multiplier cannot be promoted to a DL multiplier by changing its scale.
//! Only the modern, packed DL-only layout is eligible for direct factor edits.
//! Known enabled headers: https://forums.guru3d.com/threads/info-dl-dsr-smoothness-registry-key.451533/
//! Known disabled layout: https://github.com/ledoge/novideo_srgb/issues/128
//! Layout references:
//! https://github.com/RankFTW/RHI/blob/main/RenoDXCommander/Services/DldsrService.cs
//! https://github.com/seshonaar/sim-triple-dsr/blob/main/scripts/Invoke-DsrTripleSetup.ps1
//! https://framedsc.com/GeneralGuides/custom_dsr_resolutions.htm

use anyhow::{Result, bail, ensure};
use serde::{Deserialize, Serialize};

pub const CLASSIC: &[f64] = &[1.20, 1.50, 1.78, 2.00, 2.25, 3.00, 4.00];
// Each axis is in units of 1/10000. The UI factor is an area multiplier.
// 1.78x is the rounded name for scaling both axes by 4/3.
const AXES: &[u32] = &[10954, 12247, 13333, 14142, 15000, 17320, 20000];
const SLOTS: usize = 10;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Raw {
    pub data: Vec<u8>,
    pub multipliers: Option<Vec<u8>>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Factor {
    pub multiplier: f64,
    pub dl: bool,
}

/// Pixel-area factors. The record stores the scale for each axis instead.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DlFactors {
    pub x178: bool,
    pub x225: bool,
}

impl DlFactors {
    /// Reproduce the entire known layout, including the checksummed vacant
    /// entries. Never copy flags or padding from an unrecognized driver.
    fn records(self, smoothness: u32) -> Raw {
        let mut data = vec![0; 32];
        let mut rows = vec![0; SLOTS * 28];
        let mut scales = [(self.x178, 13333), (self.x225, 15000)]
            .into_iter()
            .filter_map(|(selected, scale)| selected.then_some(scale));
        let mut count = 0;
        for row in rows.as_chunks_mut::<28>().0 {
            put(row, 0, 0x2db);
            put(row, 4, 28);
            if let Some(scale) = scales.next() {
                put(row, 8, scale);
                put(row, 12, scale);
                put(row, 20, 1);
                count += 1;
            }
            let checksum = sum(&row[..24]);
            put(row, 24, checksum);
        }
        put(&mut data, 0, 0x1db);
        put(&mut data, 4, 32);
        // A single 2.25x factor and the pair both have 1 at byte 8.
        // The number of active rows is a separate word at byte 16.
        put(&mut data, 8, u32::from(count > 0));
        put(&mut data, 12, smoothness);
        put(&mut data, 16, count);
        put(&mut data, 20, SLOTS as u32);
        put(&mut data, 24, 28);
        let checksum = sum(&data[..28]);
        put(&mut data, 28, checksum);
        Raw {
            data,
            multipliers: Some(rows),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct State {
    pub(super) driver: String,
    edid: String,
    pub(super) raw: Raw,
    factors: Vec<Factor>,
    smoothness: u32,
}

// All callers first check the exact length of the containing structure.
fn word(bytes: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes(bytes[offset..offset + 4].try_into().unwrap())
}

fn put(bytes: &mut [u8], offset: usize, value: u32) {
    bytes[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
}

fn sum(bytes: &[u8]) -> u32 {
    bytes.iter().map(|&b| u32::from(b)).sum()
}

// New-format empty slots also carry a type, length and checksum.
fn slot_factor(bytes: &[u8], legacy: bool) -> Result<Option<Factor>> {
    if legacy && bytes.iter().all(|b| *b == 0) {
        return Ok(None);
    }
    let fields = if legacy {
        bytes
    } else {
        ensure!(
            word(bytes, 0) == 0x2db && word(bytes, 4) == 28,
            "Unrecognised NVIDIA scaling record"
        );
        ensure!(
            word(bytes, 24) == sum(&bytes[..24]),
            "Unsupported NVIDIA scaling record checksum"
        );
        &bytes[8..]
    };
    let x = word(fields, 0);
    let y = word(fields, 4);
    let flags = word(fields, 8);
    let kind = if legacy { 0 } else { word(fields, 12) };
    ensure!(
        kind <= 1 && flags == 0 && x == y,
        "Unsupported NVIDIA scaling options"
    );
    if x == 0 {
        ensure!(kind == 0, "Invalid empty scaling record");
        return Ok(None);
    }
    let Some(i) = AXES.iter().position(|axis| axis.abs_diff(x) <= 1) else {
        bail!("Unrecognised NVIDIA scaling multiplier");
    };
    let multiplier = CLASSIC[i];
    ensure!(
        kind == 0 || matches!(AXES[i], 13333 | 15000),
        "Unrecognised DLDSR factor"
    );
    Ok(Some(Factor {
        multiplier,
        dl: kind == 1,
    }))
}

impl State {
    pub(super) fn parse(edid: &str, driver: &str, raw: Raw) -> Result<Self> {
        let b = raw.data.as_slice();
        let (legacy, smoothness, count, slots, width) = match (b.len(), raw.multipliers.as_deref())
        {
            (132, table) => {
                // Some v1 drivers kept a separate table of supported factors.
                // Its entries are independent of the active slots in the header.
                // Verify it, keep the original bytes and never edit this table.
                // https://linustechtips.com/topic/904707-if-4x-dsr-is-supposed-to-be-the-max-why-does-9x-dsr-show-correctly-when-editing-the-dsr-registry-values/
                if let Some(table) = table {
                    ensure!(
                        table.len() == 24 * SLOTS,
                        "Unknown legacy NVIDIA factor table"
                    );
                    for row in table.as_chunks::<24>().0 {
                        ensure!(
                            word(row, 0) == 0x1db
                                && word(row, 4) == 24
                                && word(row, 20) == sum(&row[..20]),
                            "Unknown legacy NVIDIA factor row"
                        );
                        slot_factor(&row[8..20], true)?;
                    }
                }
                ensure!(word(b, 0) == 1, "Unsupported legacy NVIDIA scaling version");
                (true, word(b, 4), word(b, 8), &b[12..], 12)
            }
            (32, Some(slots)) if slots.len() == 28 * SLOTS => {
                ensure!(
                    word(b, 0) == 0x1db
                        && word(b, 4) == 32
                        && word(b, 8) <= 10
                        && word(b, 20) == 10
                        && word(b, 24) == 28,
                    "Unsupported NVIDIA scaling header"
                );
                ensure!(
                    word(b, 28) == sum(&b[..28]),
                    "NVIDIA scaling header failed validation"
                );
                (false, word(b, 12), word(b, 16), slots, 28)
            }
            _ => bail!("Unsupported or incomplete NVIDIA scaling format. No settings changed."),
        };
        ensure!(
            smoothness <= 100 && count <= SLOTS as u32,
            "Invalid DSR smoothness or factor count"
        );
        let mut factors = Vec::new();
        for slot in slots.chunks_exact(width) {
            if let Some(factor) = slot_factor(slot, legacy)? {
                ensure!(
                    !factors
                        .iter()
                        .any(|f: &Factor| f.multiplier == factor.multiplier),
                    "Duplicate DSR factor"
                );
                factors.push(factor);
            }
        }
        ensure!(
            factors.len() == count as usize,
            "NVIDIA scaling records do not match the header"
        );
        Ok(Self {
            edid: edid.into(),
            driver: driver.into(),
            raw,
            factors,
            smoothness,
        })
    }

    pub fn edid(&self) -> &str {
        &self.edid
    }
    pub fn legacy(&self) -> bool {
        self.raw.data.len() == 132
    }
    pub fn smoothness(&self) -> u32 {
        self.smoothness
    }
    pub fn factors(&self) -> Vec<Factor> {
        self.factors.clone()
    }

    pub(super) fn dl_only(&self) -> bool {
        !self.legacy() && self.factors.iter().all(|f| f.dl)
    }

    /// Require a byte-exact round trip before exposing direct editing. A
    /// matching header size or a familiar-looking resolution is insufficient.
    pub fn dl_factors(&self) -> Option<DlFactors> {
        if !self.dl_only() {
            return None;
        }
        let selection = DlFactors {
            x178: self.factors.iter().any(|f| f.multiplier == 1.78),
            x225: self.factors.iter().any(|f| f.multiplier == 2.25),
        };
        (selection.records(self.smoothness) == self.raw).then_some(selection)
    }

    pub fn with_dl_factors(&self, selection: DlFactors) -> Result<Self> {
        ensure!(
            self.dl_factors().is_some(),
            "Direct DLDSR selection requires a recognized DL-only or empty table."
        );
        Self::parse(
            self.edid(),
            &self.driver,
            selection.records(self.smoothness),
        )
    }

    pub fn with_smoothness(&self, value: u32) -> Result<Self> {
        ensure!(value <= 100, "Smoothness must be between 0 and 100");
        let mut raw = self.raw.clone();
        if self.legacy() {
            put(&mut raw.data, 4, value);
        } else {
            put(&mut raw.data, 12, value);
            let checksum = sum(&raw.data[..28]);
            put(&mut raw.data, 28, checksum);
        }
        Self::parse(self.edid(), &self.driver, raw)
    }

    pub fn with_classic(&self, factors: &[f64]) -> Result<Self> {
        ensure!(
            self.legacy(),
            "This monitor needs a complete NVIDIA scaling capture"
        );
        ensure!(factors.len() <= CLASSIC.len(), "Too many DSR factors");
        let mut raw = self.raw.clone();
        put(&mut raw.data, 8, factors.len() as u32);
        raw.data[12..].fill(0);
        for (i, &factor) in factors.iter().enumerate() {
            let Some(index) = CLASSIC.iter().position(|f| *f == factor) else {
                bail!("Unknown classic DSR factor");
            };
            put(&mut raw.data, 12 + i * 12, AXES[index]);
            put(&mut raw.data, 16 + i * 12, AXES[index]);
        }
        Self::parse(self.edid(), &self.driver, raw)
    }
}
