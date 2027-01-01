//! Offline suggestions. Anchor to a real GPU/mode record. Only vary independent
//! detail levels that actually appear for this game in the bundled catalogue.
//! Never extrapolate a DLSS mode, render scale, frame cap or feature switch.
use super::{Nvidia, Reference, Setting, gpu_key};
use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub struct Resources {
    pub threads: usize,
    pub ram: u64,
    pub vram: u64,
}

impl Resources {
    pub fn detect(vram: usize) -> Self {
        let mut data = MEMORYSTATUSEX {
            dwLength: size_of::<MEMORYSTATUSEX>() as u32,
            ..Default::default()
        };
        // SAFETY: the structure is writable and passes the Win32 size check.
        let ram = if unsafe { GlobalMemoryStatusEx(&mut data) } != 0 {
            data.ullTotalPhys
        } else {
            0
        };
        Self {
            threads: std::thread::available_parallelism().map_or(0, usize::from),
            ram: ram.div_ceil(1 << 30),
            vram: (vram as u64).div_ceil(1 << 30),
        }
    }

    fn ease(self, name: &str) -> bool {
        (matches!(self.threads, 1..=8)
            && [
                "crowd",
                "population",
                "traffic",
                "view distance",
                "draw distance",
            ]
            .iter()
            .any(|k| name.contains(k)))
            || ((matches!(self.ram, 1..=15) || matches!(self.vram, 1..=7))
                && name.contains("texture")
                && !name.contains("filter"))
    }
}

pub struct Variant {
    pub label: &'static str,
    pub rows: Vec<Setting>,
    pub changed: usize,
}

pub struct Plan {
    pub gpu: usize,
    pub mode: String,
    pub variants: Vec<Variant>,
    pub suggested: usize,
}

// Hardware classes are deliberately conservative. A fallback card is a
// reference only and is always labelled as such. Never treat a mobile GPU
// as its desktop namesake or offer an RTX 50-only baseline to an RTX 40.
fn fallback(gpu: &str) -> Option<&'static str> {
    let model = gpu
        .strip_prefix("rtx ")?
        .split_whitespace()
        .next()?
        .parse::<u16>()
        .ok()?;
    match model {
        3000..=5099 if gpu.contains("laptop") => Some("rtx 3060"),
        3000..=3099 | 4050..=4069 | 5050..=5069 => Some("rtx 3060"),
        4070..=4099 | 5070..=5079 => Some("rtx 4070"),
        5080..=5099 => Some("rtx 5080"),
        _ => None,
    }
}

fn pixels(mode: &str) -> Option<u64> {
    let (w, h) = mode.split_once('x')?;
    let w = w.parse::<u32>().ok()?;
    let h = h.parse::<u32>().ok()?;
    (w >= 640 && h >= 480).then_some(u64::from(w) * u64::from(h))
}

pub fn best(n: &Nvidia, gpu: &str, desktop: &str) -> Option<(usize, String)> {
    let locate = |name: &str| n.results.iter().position(|r| gpu_key(&r.gpu) == name);
    let i = locate(gpu).or_else(|| locate(fallback(gpu)?))?;
    let desired = pixels(desktop)?;
    let mode = n.results[i]
        .modes
        .keys()
        .filter_map(|s| Some((s, pixels(s)?)))
        .min_by_key(|(s, p)| (*s != desktop, p.abs_diff(desired), *p < desired))?
        .0;
    Some((i, mode.clone()))
}

const LEVELS: &[&str] = &[
    "Very Low",
    "Low",
    "Normal",
    "Mid",
    "Medium",
    "High",
    "Very High",
    "Ultra",
    "Ultra+",
    "Epic",
    "Max",
    "Maximum",
    "Extreme",
    "Cinematic",
];

fn tiers<'a>(n: &'a Nvidia, row: &Setting) -> Option<Vec<&'a str>> {
    let key = row.label.to_ascii_lowercase();
    // Distinct orderings for games with custom quality names.
    let ranks: &[&str] = match row.value.as_str() {
        "Cursed" | "Common" | "Rare" | "Legendary" | "Mythical" => {
            &["Cursed", "Common", "Rare", "Legendary", "Mythical"]
        }
        _ if n.settings.values().any(|record| {
            record
                .get(&row.label)
                .is_some_and(|v| matches!(v.as_str(), "Standard" | "Enhanced"))
        }) =>
        {
            &["Standard", "Enhanced", "High", "Ultra"]
        }
        _ => LEVELS,
    };
    if row.unavailable
        || !ranks.contains(&row.value.as_str())
        || [
            "rtx",
            "ray trac",
            "raytrac",
            "preset",
            "upscal",
            "dlss",
            "fsr",
            "xess",
            "resolution scale",
            "graphics quality",
            "anti-aliasing",
            "anisotropic",
            "dynamic resolution",
        ]
        .iter()
        .any(|s| key.contains(s))
    {
        return None;
    }
    let mut levels = Vec::new();
    for record in n.settings.values() {
        let value = record.get(&row.label)?.as_str();
        // Skip mixed numeric/enum values, conditional controls and switches.
        let rank = ranks.iter().position(|&v| v == value)?;
        if !levels.contains(&(rank, value)) {
            levels.push((rank, value));
        }
    }
    levels.sort_unstable();
    (levels.len() > 1).then(|| levels.into_iter().map(|(_, v)| v).collect())
}

fn variants(n: &Nvidia, reference: &Reference, mode: &str, hw: Resources) -> Vec<Variant> {
    let base = n.rows(reference, mode);
    let ladder: Vec<_> = base
        .iter()
        .enumerate()
        .filter_map(|(i, row)| {
            let values = tiers(n, row)?;
            let at = values.iter().position(|v| *v == row.value)?;
            let ease = hw.ease(&row.label.to_ascii_lowercase());
            let recommended = at.saturating_sub(usize::from(ease));
            Some((i, values, recommended, ease))
        })
        .collect();
    let mut variants = Vec::<Variant>::new();
    for (step, label) in [
        (-2, "Performance"),
        (-1, "Faster"),
        (0, "Suggested"),
        (1, "Detail"),
        (2, "Quality"),
    ] {
        let mut rows = base.clone();
        let mut changed = 0;
        for (i, levels, at, ease) in &ladder {
            let idx = at.saturating_add_signed(step).min(levels.len() - 1);
            let row = &mut rows[*i];
            if row.value != levels[idx] {
                row.why = format!(
                    "{} · Reference {} · {}",
                    row.label,
                    row.value,
                    if *ease && step == 0 {
                        "Reduced for available CPU threads or memory"
                    } else {
                        "VectorPanel quality adjustment"
                    }
                );
                row.value = levels[idx].to_owned();
                changed += 1;
            }
        }
        let next = Variant {
            label,
            rows,
            changed,
        };
        if let Some(last) = variants.last_mut()
            && last
                .rows
                .iter()
                .zip(&next.rows)
                .all(|(a, b)| a.value == b.value)
        {
            // Keep the detent closest to centre when the catalogue saturates.
            if step <= 0 {
                *last = next;
            }
        } else {
            variants.push(next);
        }
    }
    variants
}

pub fn build(n: &Nvidia, gpu: &str, mode: &str, hw: Resources) -> Option<Plan> {
    let (gpu, mode) = best(n, gpu, mode)?;
    let variants = variants(n, &n.results[gpu], &mode, hw);
    let suggested = variants.iter().position(|v| v.label == "Suggested")?;
    (variants.len() > 1).then_some(Plan {
        gpu,
        mode,
        variants,
        suggested,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::{by_name, games};
    #[test]
    fn choose_conservative_references() {
        let n = by_name("Cyberpunk 2077").unwrap().nvidia.as_ref().unwrap();
        for (gpu, expected) in [
            ("rtx 4090", "RTX 4090"),
            ("rtx 4090 laptop gpu", "RTX 3060"),
            ("rtx 4070 ti super", "RTX 4070"),
            ("rtx 5070", "RTX 4070"),
        ] {
            let (i, mode) = best(n, gpu, "3440x1440").unwrap();
            assert_eq!(n.results[i].gpu, expected);
            assert_eq!(mode, "3440x1440");
        }
        assert!(best(n, "unknown", "3840x2160").is_none());
        assert!(best(n, "rtx 5080", "0x0").is_none());
        assert_eq!(best(n, "rtx 4090", "3840x1600").unwrap().1, "3440x1440");
    }

    #[test]
    fn slider_uses_real_per_game_tiers_and_preserves_conditional_controls() {
        let mut count = 0;
        for n in games().iter().filter_map(|g| g.nvidia.as_ref()) {
            let Some(plan) = build(n, "rtx 4090", "3840x2160", Resources::default()) else {
                continue;
            };
            count += 1;
            let base = n.rows(&n.results[plan.gpu], &plan.mode);
            assert_eq!(plan.variants[plan.suggested].changed, 0);
            assert!((2..=5).contains(&plan.variants.len()));
            for pair in plan.variants.windows(2) {
                assert!(
                    pair[0]
                        .rows
                        .iter()
                        .zip(&pair[1].rows)
                        .any(|(a, b)| a.value != b.value)
                );
                for ((a, b), ref_row) in pair[0].rows.iter().zip(&pair[1].rows).zip(&base) {
                    assert_eq!(a.label, ref_row.label);
                    if a.value != ref_row.value || b.value != ref_row.value {
                        let values = tiers(n, ref_row).unwrap();
                        let rank = |r: &Setting| values.iter().position(|v| *v == r.value).unwrap();
                        assert!(rank(a) <= rank(b) && !a.unavailable && !b.unavailable);
                    }
                }
            }
        }
        println!("{count} adjustable games for RTX 4090 at 3840x2160");
        assert!(count >= 80, "Only {count} suggestions");
    }

    #[test]
    fn resource_limits_prefer_lower_cpu_and_texture_load() {
        let small = Resources {
            threads: 6,
            vram: 6,
            ram: 12,
        };
        assert!(small.ease("crowd density") && small.ease("texture quality"));
        assert!(!small.ease("texture filtering") && !small.ease("shadow detail"));
        assert!(!Resources::default().ease("traffic density"));
        let n = by_name("Cyberpunk 2077").unwrap().nvidia.as_ref().unwrap();
        let plan = build(n, "rtx 4090", "3840x2160", small).unwrap();
        let suggested = &plan.variants[plan.suggested];
        assert!(
            suggested
                .rows
                .iter()
                .any(|r| r.label == "Crowd Density" && r.why.contains("CPU"))
        );
    }
}
