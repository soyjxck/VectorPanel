//! Read-only, numeric HUD samples for another copy of the same executable.
//! A versioned sample keeps two games' measurements out of the same reply.
//! Window messages carry integers only. There are no files or open listeners.
use serde_json::{Value, json};
use std::{
    sync::Mutex,
    time::{Duration, Instant},
};

const FIELDS: &[&str] = &[
    "fps",
    "frame_ms",
    "one_percent_low_fps",
    "point_one_percent_low_fps",
    "present_to_render_ms",
    "present_to_display_ms",
    "dlss_sr_evaluated",
    "dlss_rr_evaluated",
    "dlss_fg_evaluated",
    "dlss_sr_rr_preset",
    "dlss_mode",
    "dlss_scale",
    "dlss_fg_preset",
    "dlss_fg_mode",
    "dlss_fg_count_target",
    "cpu_percent",
    "cpu_mhz",
    "cpu_temp_c",
    "cpu_power_w",
    "ram_used_gib",
    "gpu_percent",
    "gpu_temp_c",
    "gpu_power_w",
    "vram_used_gib",
    "gpu_mhz",
];
const STALE: usize = 1;
const MISSING: usize = 2;

#[derive(Default)]
struct Sample {
    updated: Option<Instant>,
    revision: usize,
    readings: [Option<f32>; FIELDS.len()],
}
impl Sample {
    fn update(&mut self, now: Instant, read: impl FnOnce() -> Value) {
        if self
            .updated
            .is_some_and(|last| now.duration_since(last) < Duration::from_millis(250))
        {
            return;
        }
        let data = read();
        for (name, value) in FIELDS.iter().zip(&mut self.readings) {
            *value = data[*name]
                .as_f64()
                .map(|v| v as f32)
                .filter(|v| v.is_finite());
        }
        self.updated = Some(now);
        self.revision = (self.revision + 1) & 0x7fffff;
        if self.revision <= MISSING {
            self.revision = MISSING + 1;
        }
    }

    fn query(&self, now: Instant, request: usize) -> usize {
        if self
            .updated
            .is_none_or(|at| now.duration_since(at) > Duration::from_secs(2))
        {
            return STALE;
        }
        if request == 0 {
            return self.revision;
        }
        if request >> 8 != self.revision {
            return 0;
        }
        match self.readings.get(request & 255) {
            Some(Some(value)) => (value.to_bits() as usize).wrapping_add(3),
            Some(None) => MISSING,
            None => 0,
        }
    }
}

static SAMPLE: Mutex<Sample> = Mutex::new(Sample {
    updated: None,
    revision: 0,
    readings: [None; FIELDS.len()],
});

pub(crate) fn publish(read: impl FnOnce() -> Value) {
    if let Ok(mut sample) = SAMPLE.try_lock() {
        sample.update(Instant::now(), read);
    }
}
pub(super) fn query(request: usize) -> isize {
    SAMPLE
        .lock()
        .map(|s| s.query(Instant::now(), request) as isize)
        .unwrap_or(0)
}
pub(crate) fn latest() -> Value {
    read_sample(|slot| super::send_to_tray(super::QUERY_HUD, slot))
}
fn read_sample(mut request: impl FnMut(usize) -> Option<usize>) -> Value {
    for _ in 0..2 {
        let Some(version) = request(0).filter(|v| *v != 0) else {
            return json!({"running":false});
        };
        if !(3..=0x7fffff).contains(&version) {
            break;
        }
        let mut stats = serde_json::Map::new();
        for (i, name) in FIELDS.iter().enumerate() {
            let Some(bits) = request((version << 8) | i) else {
                return json!({"running":false});
            };
            let value = match bits {
                0 | STALE => break,
                MISSING => Value::Null,
                _ => {
                    let value = f64::from(f32::from_bits((bits - 3) as u32));
                    json!((value * 10000.).round() / 10000.)
                }
            };
            stats.insert((*name).to_string(), value);
        }
        if stats.len() == FIELDS.len() {
            return json!({"running":true,"metrics":stats});
        }
    }
    json!({"running":true,"metrics":null})
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn limit_to_recent_numeric_hud_data() {
        let mut sample = Sample::default();
        let now = Instant::now();
        sample.update(now,||json!({"fps":120.5,"gpu_percent":0,"cpu_temp_c":-1.25,"path":"private","cpu_mhz":"unknown","dlss_sr_evaluated":1,"dlss_sr_rr_preset":13,"dlss_fg_count_target":null}));
        let stats = read_sample(|q| Some(sample.query(now, q)));
        assert_eq!(stats["metrics"]["fps"], 120.5);
        assert_eq!(stats["metrics"]["gpu_percent"], 0.0);
        assert_eq!(stats["metrics"]["cpu_temp_c"], -1.25);
        assert_eq!(stats["metrics"]["cpu_mhz"], Value::Null);
        assert_eq!(stats["metrics"]["dlss_sr_evaluated"], 1.0);
        assert_eq!(stats["metrics"]["dlss_sr_rr_preset"], 13.0);
        assert_eq!(stats["metrics"]["dlss_fg_count_target"], Value::Null);
        assert!(stats["metrics"].get("path").is_none());
        assert!(
            read_sample(|q| Some(sample.query(now + Duration::from_secs(3), q)))["metrics"]
                .is_null()
        );
        assert_eq!(read_sample(|_| None)["running"], false);
    }
    #[test]
    fn retry_discards_partial_samples() {
        let mut sample = Sample::default();
        let now = Instant::now();
        sample.update(now, || json!({"fps":40}));
        let next = now + Duration::from_millis(300);
        let result = read_sample(|q| {
            if q & 255 == 1 {
                sample.update(next, || json!({"fps":60,"frame_ms":16.66}));
            }
            Some(sample.query(next, q))
        });
        assert_eq!(result["metrics"]["fps"], 60.0);
    }
}
