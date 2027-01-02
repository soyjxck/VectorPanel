//! Opt-in session output. The CSV uses PresentMon's v1 column names so
//! RustCap can read it directly. The summary describes the busiest swap chain.
use super::{stream::Present, tracker::slowest_fps};
use anyhow::{Context, Result, ensure};
use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
};
use tempfile::NamedTempFile;

pub fn reports_dir() -> Result<PathBuf> {
    Ok(crate::updater::data_dir()?.join("Benchmarks"))
}

pub struct Saved {
    pub csv: PathBuf,
    pub fps: f64,
    pub count: usize,
    /// What went wrong around a report that was still saved.
    pub warning: Option<String>,
}

#[derive(Default)]
struct Chain {
    last: Option<f64>,
    times: Vec<f64>,
    render: (f64, usize),
    display: (f64, usize),
}

fn add(sum: &mut (f64, usize), value: Option<f64>) {
    if let Some(value) = value {
        sum.0 += value;
        sum.1 += 1;
    }
}

fn mean((sum, n): (f64, usize)) -> Option<f64> {
    (n > 0).then(|| sum / n as f64)
}

pub(super) struct Session {
    frames: csv::Writer<NamedTempFile>,
    folder: PathBuf,
    game: String,
    started: chrono::DateTime<chrono::Utc>,
    chains: HashMap<String, Chain>,
    count: usize,
    previous: Option<Saved>,
}

impl Session {
    pub(super) fn create(folder: &Path, game: &str) -> Result<Self> {
        fs::create_dir_all(folder)?;
        let mut frames = csv::Writer::from_writer(NamedTempFile::new_in(folder)?);
        frames.write_record([
            "Application",
            "ProcessID",
            "SwapChainAddress",
            "TimeInSeconds",
            "MsBetweenPresents",
            "PresentMode",
            "MsUntilRenderComplete",
            "MsUntilDisplayed",
            "Dropped",
        ])?;
        Ok(Self {
            frames,
            folder: folder.to_owned(),
            game: game.to_owned(),
            started: chrono::Utc::now(),
            chains: HashMap::new(),
            count: 0,
            previous: None,
        })
    }

    pub(super) fn push(&mut self, row: Present<'_>) -> Result<()> {
        // Keep each part within RustCap's row limit, and bound RAM on long sessions.
        if self.count >= 3_000_000 {
            let next = Self::create(&self.folder, &self.game)?;
            self.previous = std::mem::replace(self, next).finish()?;
        }
        let key = row.swap_chain.to_ascii_lowercase();
        ensure!(
            self.chains.len() < 4096 || self.chains.contains_key(&key),
            "Too many swap chains for this report."
        );
        let chain = self.chains.entry(key).or_default();
        if chain.last.is_some_and(|last| last >= row.timestamp_ms) {
            return Ok(());
        }
        self.frames.serialize((
            self.game.as_str(),
            row.pid,
            row.swap_chain,
            row.timestamp_ms / 1000.,
            row.duration_ms,
            row.present_mode,
            row.render_ms,
            row.display_ms,
            row.dropped.map(u8::from),
        ))?;
        chain.times.push(row.duration_ms);
        chain.last = Some(row.timestamp_ms);
        add(&mut chain.render, row.render_ms);
        add(&mut chain.display, row.display_ms);
        self.count += 1;
        Ok(())
    }

    pub(super) fn finish(self) -> Result<Option<Saved>> {
        let Some((address, mut chain)) = self.chains.into_iter().max_by_key(|(_, v)| v.times.len())
        else {
            return Ok(self.previous);
        };
        let count = chain.times.len();
        let mean_ms = chain.times.iter().sum::<f64>() / count as f64;
        let fps = 1000. / mean_ms;
        let summary = serde_json::json!({
            "application":self.game,
            "started_utc":self.started.to_rfc3339(),
            "finished_utc":chrono::Utc::now().to_rfc3339(),
            "busiest_swap_chain":address,
            "presents":count,
            "all_chains_presents":self.count,
            "average_fps":fps,
            "mean_frame_ms":mean_ms,
            "one_percent_low_fps":slowest_fps(&mut chain.times,100),
            "point_one_percent_low_fps":slowest_fps(&mut chain.times,1000),
            "mean_present_to_render_complete_ms":mean(chain.render),
            "mean_present_to_display_ms":mean(chain.display),
        });
        let frames = self.frames.into_inner().map_err(|e| e.into_error())?;
        let info = NamedTempFile::new_in(&self.folder)?;
        serde_json::to_writer_pretty(info.as_file(), &summary)?;
        let name: String = self
            .game
            .chars()
            .take(56)
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '-' {
                    c
                } else {
                    '_'
                }
            })
            .collect();
        let file = format!(
            "{}-{}-{:08x}",
            self.started.format("%Y%m%d-%H%M%S"),
            name,
            getrandom::u32().map_err(|e| anyhow::anyhow!("{e}"))?
        );
        let csv = self.folder.join(format!("{file}.csv"));
        let json = self.folder.join(format!("{file}.json"));
        frames.persist_noclobber(&csv)?;
        info.persist_noclobber(json)
            .with_context(|| format!("Only the frame CSV was saved to {}", csv.display()))?;
        Ok(Some(Saved {
            csv,
            fps,
            count,
            warning: None,
        }))
    }
}
