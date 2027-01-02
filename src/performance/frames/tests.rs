use super::{
    stream::{self, Event, Generation, Present},
    tracker::Tracker,
};
use std::{
    io::Read,
    time::{Duration, Instant},
};

struct Chunks<'a>(&'a [u8]);

impl Read for Chunks<'_> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = buf.len().min(3);
        self.0.read(&mut buf[..n])
    }
}

const HEADER: &str = "Application,ProcessID,SwapChainAddress,TimeInMs,MsBetweenPresents\n";

fn row(ms: f64, delta: f64, chain: &str) -> Present<'_> {
    Present {
        pid: 42,
        name: "Game.exe",
        swap_chain: chain,
        present_mode: "",
        generation: None,
        timestamp_ms: ms,
        duration_ms: delta,
        render_ms: None,
        display_ms: None,
        dropped: None,
    }
}

#[test]
fn fragmented_csv_supports_quotes_bom_seconds_and_reordered_headers() {
    let csv = format!(
        "\u{feff}PresentMon console\r\n{HEADER}\
        \"C:\\Games, Inc\\Game.exe\",42,0x1,1000,12\r\n\
        TimeInSeconds,ProcessID,SwapChainAddress,msBetweenPresents,Application\r\n\
        1.016,42,0x1,16,\"C:\\Games, Inc\\Game.exe\"\r\n\
        1.032,42,0x1,16,C:\\Games, Inc\\Game.exe\r\n"
    );
    let now = Instant::now();
    let mut tracker = Tracker::default();
    let mut times = Vec::new();
    stream::read(Chunks(csv.as_bytes()), |event| {
        if let Event::Frame(frame) = event {
            assert_eq!(frame.name, r"C:\Games, Inc\Game.exe");
            times.push(frame.timestamp_ms);
            tracker.record(frame, now);
        }
        true
    })
    .unwrap();
    assert_eq!(times, [1000., 1016.]);
    let stats = tracker.stats(now).unwrap();
    assert_eq!(stats.mean_ms, 14.);
    assert_eq!(stats.fps, 1000. / 14.);
    assert!(stats.low.is_none());
}

#[test]
fn a_name_outside_utf8_does_not_reject_the_row() {
    let mut csv = HEADER.as_bytes().to_vec();
    csv.extend(b"Pok\xe9mon.exe,42,0x1,1000,12\nGame.exe,42,0x1,1016,16\n");
    let mut names = Vec::new();
    stream::read(Chunks(&csv), |event| {
        if let Event::Frame(frame) = event {
            names.push((frame.name.to_owned(), frame.duration_ms));
        }
        true
    })
    .unwrap();
    assert_eq!(
        names,
        [
            ("Pok\u{fffd}mon.exe".to_owned(), 12.),
            ("Game.exe".to_owned(), 16.)
        ]
    );
}

#[test]
fn a_saved_report_survives_a_later_problem() {
    let saved = || super::Saved {
        csv: "report.csv".into(),
        fps: 60.,
        count: 100,
        warning: None,
    };
    let problem = || Err(anyhow::anyhow!("PresentMon stopped."));
    let kept = super::outcome(Ok(Some(saved())), problem())
        .unwrap()
        .unwrap();
    assert_eq!(kept.count, 100);
    assert_eq!(kept.warning.as_deref(), Some("PresentMon stopped."));
    let clean = super::outcome(Ok(Some(saved())), Ok(())).unwrap().unwrap();
    assert!(clean.warning.is_none());
    assert!(super::outcome(Ok(None), problem()).is_err());
    assert!(super::outcome(Err(anyhow::anyhow!("Disk full")), Ok(())).is_err());
    let result = super::outcome(Err(anyhow::anyhow!("Only the CSV was saved")), problem());
    let Err(error) = result else {
        panic!("Both operations failed")
    };
    let message = format!("{error:#}");
    assert!(message.contains("PresentMon stopped") && message.contains("Only the CSV was saved"));
}

#[test]
fn readers_that_never_end_share_one_deadline() {
    let (open, pipe) = std::sync::mpsc::channel::<()>();
    let pipe = std::sync::Arc::new(std::sync::Mutex::new(pipe));
    let stuck = || {
        let pipe = pipe.clone();
        std::thread::spawn(move || drop(pipe.lock().map(|pipe| pipe.recv())))
    };
    let (first, second) = (stuck(), stuck());
    let deadline = Instant::now() + Duration::from_millis(100);
    assert!(super::join(first, deadline, "First").is_err());
    let late = Instant::now();
    assert!(super::join(second, deadline, "Second").is_err());
    assert!(late.elapsed() < Duration::from_millis(90));
    let done = std::thread::spawn(|| 7);
    while !done.is_finished() {
        std::thread::yield_now();
    }
    assert_eq!(super::join(done, deadline, "Third").unwrap(), 7);
    drop(open);
}

#[test]
fn rejects_invalid_rows_ambiguous_headers_and_runaway_records() {
    let csv = format!(
        "{HEADER}Game.exe,42,0x1,1,NaN\nGame.exe,42,0x1,2,0\nGame.exe,42,0x1,3,-1\nGame.exe,42,0x0,4,20\nGame.exe,42,0x1,inf,20\n"
    );
    let mut rejected = 0;
    stream::read(csv.as_bytes(), |event| {
        if matches!(event, Event::Rejected) {
            rejected += 1;
        }
        true
    })
    .unwrap();
    assert_eq!(rejected, 5);
    let duplicate = HEADER.replace("ProcessID", "ProcessID,ProcessID");
    assert!(stream::read(duplicate.as_bytes(), |_| true).is_err());
    let runaway = format!("{HEADER}\"{}", "a".repeat(90_000));
    assert!(stream::read(runaway.as_bytes(), |_| true).is_err());
}

#[test]
fn slowest_whole_percent_is_inverted_after_averaging_and_ages_out() {
    let mut tracker = Tracker::default();
    let now = Instant::now();
    let mut t = 0.;
    for n in 1..=200 {
        let ms = match n {
            1 => 40.,
            2 => 20.,
            _ => 10.,
        };
        t += ms;
        tracker.record(row(t, ms, "0x1"), now);
        if n == 99 {
            assert!(tracker.stats(now).unwrap().low.is_none());
        }
        if n == 100 {
            assert_eq!(tracker.stats(now).unwrap().low, Some(25.));
        }
    }
    let stats = tracker.stats(now).unwrap();
    assert_eq!(stats.low, Some(1000. / 30.));
    assert_eq!(stats.mean_ms, 10.);
    assert_eq!(stats.fps, 100.);
    assert_eq!(stats.recent_ms.len(), 60);
    for _ in 0..3000 {
        t += 10.;
        tracker.record(row(t, 10., "0x1"), now);
    }
    let stats = tracker.stats(now).unwrap();
    assert_eq!(stats.low, Some(100.));
    assert_eq!(stats.samples, 3000);
}

#[test]
fn swap_chains_never_mix_and_stale_rows_do_not_keep_a_game_live() {
    let mut tracker = Tracker::default();
    let now = Instant::now();
    for i in 1..=100 {
        tracker.record(row(i as f64 * 10., 10., "0xA"), now);
        if i % 2 == 0 {
            tracker.record(row(i as f64 * 10., 20., "0xB"), now);
        }
    }
    tracker.record(row(500., 800., "0xa"), now + Duration::from_secs(1));
    let stats = tracker.stats(now).unwrap();
    assert_eq!(stats.fps, 100.);
    assert_eq!(stats.samples, 100);
    let later = now + Duration::from_secs(2);
    assert!(tracker.stats(later).is_none());
    tracker.record(row(3000., 20., "0xA"), later);
    assert!(tracker.stats(later).is_none());
    tracker.record(row(3020., 20., "0xA"), later);
    let stats = tracker.stats(later).unwrap();
    assert_eq!(stats.fps, 50.);
    assert!(stats.low.is_none());
}

#[test]
fn v1_console_columns_use_inter_present_times_and_ignore_missing_values() {
    let csv = concat!(
        "Application,ProcessID,SwapChainAddress,Runtime,SyncInterval,PresentFlags,Dropped,TimeInSeconds,msInPresentAPI,msBetweenPresents,AllowsTearing,PresentMode\n",
        "Game.exe,42,0xAB,DXGI,0,0,0,0.001,0.15,NA,1,Hardware: Independent Flip\n",
        "Game.exe,42,0xAB,DXGI,0,0,0,0.017,0.25,16,1,Hardware: Independent Flip\n",
        "Game.exe,42,0xAB,DXGI,0,0,1,0.037,0.30,20,1,Hardware: Independent Flip\n",
    );
    let now = Instant::now();
    let mut tracker = Tracker::default();
    stream::read(csv.as_bytes(), |event| {
        if let Event::Frame(row) = event {
            tracker.record(row, now);
        }
        true
    })
    .unwrap();
    let stats = tracker.stats(now).unwrap();
    assert_eq!(stats.samples, 2);
    assert_eq!(stats.mean_ms, 18.);
    assert_eq!(stats.fps, 1000. / 18.);
}

#[test]
fn default_csv_keeps_generated_display_labels_without_double_counting_presents() {
    let csv = concat!(
        "Application,ProcessID,SwapChainAddress,PresentRuntime,SyncInterval,PresentFlags,AllowsTearing,PresentMode,FrameType,TimeInMs,MsBetweenSimulationStart,MsBetweenPresents,MsBetweenDisplayChange,MsInPresentAPI,MsRenderPresentLatency,MsUntilDisplayed\n",
        "Game.exe,42,0x1,DXGI,0,0,1,Flip,Application,16,NA,16,16,1,5,8\n",
        "Game.exe,42,0x1,DXGI,0,0,1,Flip,Application,32,NA,16,8,1,5,8\n",
        "Game.exe,42,0x1,DXGI,0,0,1,Flip,Intel XeSS-FG,32,NA,16,8,1,5,16\n",
        "Game.exe,42,0x1,DXGI,0,0,1,Flip,AMD AFMF,48,NA,16,8,1,5,8\n",
        "Game.exe,42,0x1,DXGI,0,0,1,Flip,Application,48,NA,16,8,1,5,16\n",
    );
    let now = Instant::now();
    let mut tracker = Tracker::default();
    let mut labels = Vec::new();
    stream::read(Chunks(csv.as_bytes()), |event| {
        if let Event::Frame(frame) = event {
            tracker.record(frame, now);
            if let Some(s) = tracker.stats(now) {
                labels.push(s.reported_generation().map(Generation::label));
            }
        }
        true
    })
    .unwrap();
    assert_eq!(
        labels,
        [
            None,
            Some("Intel XeSS-FG"),
            Some("AMD AFMF"),
            Some("AMD AFMF")
        ]
    );
    let stats = tracker.stats(now).unwrap();
    assert_eq!(stats.samples, 3);
    assert_eq!(stats.fps, 62.5);
    assert_eq!(stats.render_ms, Some(5.));
    assert_eq!(stats.display_ms, Some(8.));
    assert_eq!(stats.recent_ms, [16.; 3]);
}

#[test]
fn only_explicit_supported_types_on_the_busiest_chain_count_as_evidence() {
    let csv = concat!(
        "Application,ProcessID,SwapChainAddress,TimeInMs,MsBetweenPresents,FrameType,Dropped\n",
        "Game.exe,42,0x1,10,10,Application,0\n",
        "Game.exe,42,0x1,20,10,Unknown,0\n",
        "Game.exe,42,0x2,20,10,Intel XeSS-FG,0\n",
        "Game.exe,42,0x1,30,10,AMD AFMF,1\n",
        "Game.exe,42,0x2,30,10,Intel XeSS-FG,0\n",
        "Game.exe,42,0x1,40,10,DLSS,0\n",
        "Game.exe,42,0x1,50,10,,0\n",
        "Game.exe,42,0x1,60,10,Repeated,0\n",
        "Application,ProcessID,SwapChainAddress,TimeInMs,MsBetweenPresents\n",
        "Game.exe,42,0x1,70,10\n",
    );
    let now = Instant::now();
    let mut tracker = Tracker::default();
    stream::read(csv.as_bytes(), |event| {
        if let Event::Frame(frame) = event {
            if frame.swap_chain == "0x1" {
                assert_eq!(frame.generation, None);
            }
            tracker.record(frame, now);
        }
        true
    })
    .unwrap();
    let stats = tracker.stats(now).unwrap();
    assert_eq!(stats.samples, 7);
    assert_eq!(stats.reported_generation(), None);
}

#[test]
fn frame_labels_age_out_in_both_trace_time_and_wall_time() {
    let now = Instant::now();
    let mut tracker = Tracker::default();
    tracker.record(row(10., 10., "0x1"), now);
    let mut generated = row(20., 10., "0x1");
    generated.generation = Some(Generation::IntelXeSS);
    tracker.record(generated, now);
    let mut stats = tracker.stats(now).unwrap();
    assert_eq!(stats.reported_generation(), Some(Generation::IntelXeSS));
    stats.generation.as_mut().unwrap().1 -= Duration::from_secs(1);
    assert!(stats.fresh() && stats.reported_generation().is_none());
    let later = now + Duration::from_secs(1);
    tracker.record(generated, later);
    assert!(tracker.stats(later).unwrap().generation.is_none());
    let mut tracker = Tracker::default();
    tracker.record(generated, now);
    tracker.record(row(1010., 10., "0x1"), now);
    assert!(tracker.stats(now).unwrap().generation.is_some());
    tracker.record(row(1020., 10., "0x1"), now);
    assert!(tracker.stats(now).unwrap().generation.is_none());
}

#[test]
fn timings_skip_missing_or_dropped_display_events() {
    let csv = concat!(
        "Application,ProcessID,SwapChainAddress,TimeInMs,MsBetweenPresents,MsUntilRenderComplete,MsUntilDisplayed,Dropped\n",
        "Game.exe,42,0x1,16,16,3.5,8,0\n",
        "Game.exe,42,0x1,32,16,NA,12,1\n",
        "Game.exe,42,0x1,48,16,-1,NA,0\n",
        "Game.exe,42,0x1,64,16,5.5,10,0\n",
    );
    let mut tracker = Tracker::default();
    let now = Instant::now();
    stream::read(csv.as_bytes(), |event| {
        if let Event::Frame(frame) = event {
            tracker.record(frame, now);
        }
        true
    })
    .unwrap();
    let data = tracker.stats(now).unwrap();
    assert_eq!(data.render_ms, Some(4.5));
    assert_eq!(data.display_ms, Some(9.));
    assert_eq!(data.samples, 4);
}

#[test]
fn a_benchmark_round_trips_presentmon_csv_and_summarizes_one_chain() -> anyhow::Result<()> {
    let dir =
        tempfile::tempdir_in(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("target"))?;
    let mut report = super::benchmark::Session::create(dir.path(), "Test, Game.exe")?;
    for i in 1..=1000 {
        let mut frame = row(i as f64 * 10., if i == 1 { 40. } else { 10. }, "0xA");
        frame.render_ms = Some(4.);
        frame.display_ms = Some(8.);
        frame.dropped = Some(false);
        report.push(frame)?;
        if i % 2 == 0 {
            report.push(row(i as f64 * 10., 20., "0xB"))?;
        }
    }
    let saved = report.finish()?.unwrap();
    let summary: serde_json::Value =
        serde_json::from_reader(std::fs::File::open(saved.csv.with_extension("json"))?)?;
    assert_eq!(saved.count, 1000);
    assert_eq!(summary["presents"], 1000);
    assert_eq!(summary["point_one_percent_low_fps"], 25.);
    assert_eq!(summary["mean_present_to_render_complete_ms"], 4.);
    let mut tracker = Tracker::default();
    let mut count = 0;
    let now = Instant::now();
    stream::read(std::fs::File::open(saved.csv)?, |event| {
        if let Event::Frame(frame) = event {
            assert_eq!(frame.name, "Test, Game.exe");
            tracker.record(frame, now);
            count += 1;
        }
        true
    })?;
    assert_eq!(count, 1500);
    assert_eq!(tracker.stats(now).unwrap().point_one_low, Some(25.));
    Ok(())
}
