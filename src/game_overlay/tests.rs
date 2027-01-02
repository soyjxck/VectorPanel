use super::*;
use std::{
    mem::offset_of,
    sync::{
        atomic::{AtomicU32, Ordering},
        mpsc,
    },
};
use windows_sys::Win32::System::{
    Memory::{FILE_MAP_READ, OpenFileMappingW},
    Threading::{CreateEventW, MUTEX_MODIFY_STATE, OpenMutexW, SetEvent},
};

// Exercise real Win32 handles with a synthetic foreground ID. The low bits
// intentionally differ from Windows process IDs. No game or desktop is needed.
struct Game(u32, OwnedHandle, OwnedHandle);

impl Game {
    fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(1);
        let pid = (std::process::id() << 8) | NEXT.fetch_add(4, Ordering::Relaxed);
        let pulse = unsafe { owned(CreateEventW(null(), 0, 0, name(pid, "Pulse").as_ptr())) };
        assert_ne!(unsafe { GetLastError() }, ERROR_ALREADY_EXISTS);
        let drawn = unsafe { owned(CreateEventW(null(), 0, 0, name(pid, "MenuDrawn").as_ptr())) };
        assert_ne!(unsafe { GetLastError() }, ERROR_ALREADY_EXISTS);
        Self(pid, pulse.unwrap(), drawn.unwrap())
    }

    fn pulse(&self) {
        assert_ne!(unsafe { SetEvent(self.1.as_raw_handle()) }, 0);
    }

    fn confirm_draw(&self) {
        assert_ne!(unsafe { SetEvent(self.2.as_raw_handle()) }, 0);
    }

    fn connect(&self, now: Instant) -> Bridge {
        let mut bridge = Bridge::default();
        self.pulse();
        assert_eq!(bridge.poll_at(Some(self.0), now), Some(self.0));
        bridge
    }

    fn open(&self, access: u32) -> Option<OwnedHandle> {
        unsafe { owned(OpenFileMappingW(access, 0, name(self.0, "Frame").as_ptr())) }
    }

    fn lock(&self) -> OwnedHandle {
        unsafe {
            owned(OpenMutexW(
                SYNCHRONIZATION_SYNCHRONIZE | MUTEX_MODIFY_STATE,
                0,
                name(self.0, "Lock").as_ptr(),
            ))
            .unwrap()
        }
    }

    fn read(&self) -> Frame {
        let lock = self.lock();
        assert_eq!(
            unsafe { WaitForSingleObject(lock.as_raw_handle(), 0) },
            WAIT_OBJECT_0
        );
        let frame = read_mapping(&self.open(FILE_MAP_READ).unwrap());
        assert_ne!(unsafe { ReleaseMutex(lock.as_raw_handle()) }, 0);
        frame
    }
}

fn read_mapping(mapping: &OwnedHandle) -> Frame {
    // SAFETY: The tests read a full view under the render lock or after the
    // synchronous drop of the only writer. All bit patterns are valid.
    unsafe {
        let view = MapViewOfFile(
            mapping.as_raw_handle(),
            FILE_MAP_READ,
            0,
            0,
            size_of::<Frame>(),
        );
        assert!(!view.Value.is_null());
        let frame = view.Value.cast::<Frame>().read_volatile();
        assert_ne!(UnmapViewOfFile(view), 0);
        frame
    }
}

#[test]
fn shared_layout_and_utf8_are_stable() {
    assert_eq!(size_of::<Frame>(), 2136);
    assert_eq!(offset_of!(Frame, tick_ms), 16);
    assert_eq!(offset_of!(Frame, menu_hint), 24);
    assert_eq!(offset_of!(Frame, indicator), 88);
    assert_eq!(offset_of!(Frame, toast), 216);
    assert_eq!(offset_of!(Frame, hud), 472);
    assert_eq!(offset_of!(Frame, rows), 984);
    assert_eq!(size_of::<Row>(), 192);
    assert_eq!(offset_of!(Row, detail), 96);
    let mut bytes = [0xff; 5];
    put(&mut bytes, "a麺b");
    assert_eq!(bytes, *b"a\xe9\xba\xba\0");
    put(&mut bytes, "ab麺");
    assert_eq!(bytes, *b"ab\0\0\0");
    put(&mut bytes, "x\0hidden");
    assert_eq!(bytes, *b"x\0\0\0\0");
    put(&mut bytes, "\nA\t\x7f");
    assert_eq!(bytes, *b" A  \0");
    put(&mut [], "text");
    assert_eq!(
        String::from_utf16(&name(31, "Pulse")).unwrap(),
        "Local\\VectorPanel.Native.1.31.Pulse\0"
    );
}

#[test]
fn legacy_signals_and_incomplete_native_renderers_cannot_activate() {
    let Game(pid, pulse, drawn) = Game::new();
    let mut bridge = Bridge::default();
    let now = Instant::now();
    let legacy = |suffix| {
        let key: Vec<u16> = format!("Local\\VectorPanel.Overlay.1.{pid}.{suffix}\0")
            .encode_utf16()
            .collect();
        unsafe { owned(CreateEventW(null(), 0, 1, key.as_ptr())).unwrap() }
    };
    let (_old_pulse, _old_drawn) = (legacy("Pulse"), legacy("MenuDrawn"));
    assert_eq!(bridge.poll_allowed(Some(pid), Mode::Automatic, now), None);
    drop(drawn);
    assert_ne!(unsafe { SetEvent(pulse.as_raw_handle()) }, 0);
    assert_eq!(
        bridge.poll_allowed(Some(pid), Mode::Automatic, now + PROBE_INTERVAL),
        None
    );
    assert!(bridge.link.is_none());
}

#[test]
fn real_read_only_mapping_is_stamped_and_clears_on_opt_out() {
    let game = Game::new();
    let now = Instant::now();
    let mut bridge = game.connect(now);
    assert!(game.open(FILE_MAP_WRITE).is_none());
    let mut frame = Frame {
        magic: 0,
        size: 0,
        pid: u32::MAX,
        tick_ms: u64::MAX,
        flags: MENU | HUD | INDICATOR | TOAST | RECORDING | RIGHT | BOTTOM | LOCAL_FPS,
        ..Default::default()
    };
    put(&mut frame.rows[5].detail, "123 fps");
    let before = unsafe { GetTickCount64() };
    assert!(bridge.publish_at(Some(game.0), &frame, now));
    let read = game.read();
    assert_eq!(
        (read.magic, read.size, read.pid, read.flags),
        (0x3150_4756, 2136, game.0, 255)
    );
    assert!((before..=unsafe { GetTickCount64() }).contains(&read.tick_ms));
    assert_eq!(read.rows[5].detail, frame.rows[5].detail);
    let reader = game.open(FILE_MAP_READ).unwrap();
    assert_eq!(
        bridge.poll(false, &Catalog::default()),
        (Mode::Desktop, None)
    );
    let cleared = read_mapping(&reader);
    assert_eq!((cleared.pid, cleared.tick_ms, cleared.flags), (0, 0, 0));
    assert_eq!(cleared.rows[5].detail, [0; 96]);
    drop(reader);
    assert!(game.open(FILE_MAP_READ).is_none());
    assert!(!bridge.publish(&frame));
}

#[test]
fn auto_reset_pulse_must_renew_and_foreground_must_match() {
    let first = Game::new();
    let second = Game::new();
    let mut bridge = Bridge::default();
    let mut now = Instant::now();
    assert_eq!(bridge.poll_at(Some(first.0), now), None);
    first.pulse();
    assert_eq!(bridge.poll_at(Some(first.0), now), None);
    now += PROBE_INTERVAL;
    assert_eq!(bridge.poll_at(Some(first.0), now), Some(first.0));
    now += TTL;
    first.pulse();
    assert_eq!(bridge.poll_at(Some(first.0), now), Some(first.0));
    now += TTL;
    assert_eq!(bridge.poll_at(Some(first.0), now), Some(first.0));
    assert_eq!(
        bridge.poll_at(Some(first.0), now + Duration::from_millis(1)),
        None
    );
    assert!(first.open(FILE_MAP_READ).is_none());
    second.pulse();
    assert_eq!(bridge.poll_at(Some(second.0), now), Some(second.0));
    assert!(!bridge.publish_at(Some(first.0), &Frame::default(), now));
    assert!(second.open(FILE_MAP_READ).is_none());
}

#[test]
fn desktop_policy_ignores_live_renderers_and_revoking_closes_the_mapping() {
    let game = Game::new();
    let mut bridge = Bridge::default();
    let now = Instant::now();
    let pid = Some(game.0);
    game.pulse();
    assert_eq!(bridge.poll_allowed(pid, Mode::Desktop, now), None);
    assert!(game.open(FILE_MAP_READ).is_none());
    // The unapproved path didn't even consume the auto-reset event.
    assert_eq!(bridge.poll_allowed(pid, Mode::Automatic, now), pid);
    assert!(!bridge.menu_ready());
    assert!(bridge.publish_at(
        pid,
        &Frame {
            flags: MENU,
            ..Default::default()
        },
        now
    ));
    assert!(!bridge.menu_ready());
    game.confirm_draw();
    assert_eq!(bridge.poll_allowed(pid, Mode::Automatic, now), pid);
    assert!(bridge.menu_ready());
    let mapping = game.open(FILE_MAP_READ).unwrap();
    assert_eq!(bridge.poll_allowed(pid, Mode::Desktop, now), None);
    assert_eq!(read_mapping(&mapping).flags, 0);
    assert!(!bridge.publish_at(pid, &Frame::default(), now));
}

#[test]
fn automatic_reconnects_after_a_heartbeat_timeout() {
    let game = Game::new();
    let mut now = Instant::now();
    let mut bridge = game.connect(now);
    let pid = Some(game.0);
    now += TTL + Duration::from_millis(1);
    assert_eq!(bridge.poll_allowed(pid, Mode::Automatic, now), None);
    assert!(game.open(FILE_MAP_READ).is_none());
    assert!(!bridge.menu_failed());
    game.pulse();
    assert_eq!(
        bridge.poll_allowed(pid, Mode::Automatic, now + PROBE_INTERVAL),
        pid
    );
}

#[test]
fn an_interruption_ends_after_a_while_or_when_focus_changes() {
    let game = Game::new();
    let pid = Some(game.0);
    let mut now = Instant::now();
    let mut bridge = Bridge::default();
    assert_eq!(bridge.poll_allowed(pid, Mode::Automatic, now), None);
    assert!(!bridge.interrupted(now));
    now += PROBE_INTERVAL;
    game.pulse();
    assert_eq!(bridge.poll_allowed(pid, Mode::Automatic, now), pid);
    assert!(!bridge.interrupted(now));
    now += TTL + Duration::from_millis(1);
    assert_eq!(bridge.poll_allowed(pid, Mode::Automatic, now), None);
    assert!(bridge.interrupted(now));
    now += INTERRUPTION;
    assert_eq!(bridge.poll_allowed(pid, Mode::Automatic, now), None);
    assert!(!bridge.interrupted(now));
    game.pulse();
    now += PROBE_INTERVAL;
    assert_eq!(bridge.poll_allowed(pid, Mode::Automatic, now), pid);
    now += TTL + Duration::from_millis(1);
    assert_eq!(bridge.poll_allowed(pid, Mode::Automatic, now), None);
    assert!(bridge.interrupted(now));
    assert_eq!(bridge.poll_allowed(None, Mode::Desktop, now), None);
    assert!(!bridge.interrupted(now));
}

#[test]
fn pulsing_but_invisible_menu_falls_back_and_waits_for_refocus() {
    let game = Game::new();
    let mut now = Instant::now();
    let mut bridge = game.connect(now);
    let pid = Some(game.0);
    let menu = Frame {
        flags: MENU,
        ..Default::default()
    };
    // An earlier menu's signal cannot confirm this request.
    game.confirm_draw();
    assert!(bridge.publish_at(pid, &menu, now));
    assert_eq!(bridge.poll_at(pid, now), pid);
    assert!(!bridge.menu_ready());
    now += TTL;
    game.pulse();
    assert_eq!(bridge.poll_at(pid, now), pid);
    assert!(bridge.publish_at(pid, &menu, now));
    now += Duration::from_millis(1);
    game.pulse();
    assert_eq!(bridge.poll_at(pid, now), None);
    assert!(bridge.menu_failed());
    assert!(game.open(FILE_MAP_READ).is_none());
    now += TTL;
    game.pulse();
    assert_eq!(bridge.poll_at(pid, now), None);
    assert_eq!(bridge.poll_at(None, now), None);
    game.pulse();
    assert_eq!(bridge.poll_at(pid, now), pid);
    assert!(!bridge.menu_failed());
}

#[test]
fn active_menu_needs_renewals_but_idle_hud_does_not() {
    let game = Game::new();
    let mut now = Instant::now();
    let mut bridge = game.connect(now);
    let pid = Some(game.0);
    let menu = Frame {
        flags: MENU,
        ..Default::default()
    };
    assert!(bridge.publish_at(pid, &menu, now));
    for _ in 0..3 {
        now += TTL;
        game.pulse();
        game.confirm_draw();
        assert_eq!(bridge.poll_at(pid, now), pid);
        assert!(bridge.menu_ready());
        assert!(bridge.publish_at(pid, &menu, now));
    }
    assert!(bridge.publish_at(
        pid,
        &Frame {
            flags: HUD,
            ..Default::default()
        },
        now
    ));
    now += TTL * 2;
    game.pulse();
    assert_eq!(bridge.poll_at(pid, now), pid);
    assert!(!bridge.menu_ready());
    assert!(bridge.publish_at(pid, &menu, now));
    game.confirm_draw();
    assert_eq!(bridge.poll_at(pid, now), pid);
    assert!(bridge.menu_ready());
    now += TTL + Duration::from_millis(1);
    game.pulse();
    assert_eq!(bridge.poll_at(pid, now), None);
    assert!(bridge.menu_failed());
}

#[test]
#[ignore = "Requires the x64 and Win32 native_host_test Release builds"]
fn native_bridge_roundtrip() -> anyhow::Result<()> {
    use std::{path::Path, process::Command, thread};
    for arch in ["x64", "Win32"] {
        let exe = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target/native-d3d11")
            .join(arch)
            .join("Release/native_host_test.exe");
        let mut host = Command::new(&exe).args(["--warp", "--bridge"]).spawn()?;
        let mut games = Catalog::default();
        let mut bridge = Bridge::default();
        let pid = Some(host.id());
        let start = Instant::now();
        // An approval for the same filename in another directory cannot
        // grant this process access, even if it's already sending events.
        games.set(
            exe.parent().unwrap().join("other/native_host_test.exe"),
            Mode::Automatic,
        )?;
        assert_eq!(
            bridge.poll_focused(pid, &games, start),
            (Mode::Desktop, None)
        );
        games.set(exe.clone(), Mode::Automatic)?;
        let mut menu = Frame {
            flags: MENU,
            ..Default::default()
        };
        put(&mut menu.rows[0].label, "Bridge test");
        let mut published = false;
        let mut acknowledged = false;
        let status = loop {
            if let Some(status) = host.try_wait()? {
                break status;
            }
            if start.elapsed() > Duration::from_secs(12) {
                let _ = host.kill();
                let _ = host.wait();
                anyhow::bail!("{arch} native bridge test timed out");
            }
            let now = Instant::now();
            if !acknowledged && bridge.poll_focused(pid, &games, now).1 == pid {
                if !published {
                    assert!(!bridge.menu_ready());
                    published = bridge.publish_at(pid, &menu, now);
                } else if bridge.menu_ready() {
                    acknowledged = bridge.publish_at(pid, &Frame::default(), now);
                }
            }
            thread::sleep(Duration::from_millis(10));
        };
        assert!(status.success() && acknowledged, "{arch} bridge, {status}");
        // Simulate one more stale foreground PID after the process exits.
        assert_eq!(
            bridge.poll_focused(pid, &games, Instant::now()),
            (Mode::Desktop, None)
        );
        assert!(bridge.link.is_none());
    }
    Ok(())
}

#[test]
fn existing_objects_are_never_adopted() {
    let game = Game::new();
    let mut bridge = Bridge::default();
    let now = Instant::now();
    let stale = unsafe {
        owned(CreateFileMappingW(
            INVALID_HANDLE_VALUE,
            null(),
            PAGE_READWRITE,
            0,
            1,
            name(game.0, "Frame").as_ptr(),
        ))
        .unwrap()
    };
    game.pulse();
    assert_eq!(bridge.poll_at(Some(game.0), now), None);
    drop(stale);
    let stale = unsafe { owned(CreateMutexW(null(), 0, name(game.0, "Lock").as_ptr())).unwrap() };
    game.pulse();
    assert_eq!(bridge.poll_at(Some(game.0), now + PROBE_INTERVAL), None);
    drop(stale);
    game.pulse();
    assert_eq!(
        bridge.poll_at(Some(game.0), now + PROBE_INTERVAL * 2),
        Some(game.0)
    );
}

#[test]
fn contended_mutex_skips_publication_and_abandoned_mutex_recovers() {
    let game = Game::new();
    let now = Instant::now();
    let mut bridge = game.connect(now);
    let lock = game.lock();
    let (ready, started) = mpsc::channel();
    let (done, finish) = mpsc::channel();
    let owner = std::thread::spawn(move || {
        assert_eq!(
            unsafe { WaitForSingleObject(lock.as_raw_handle(), 0) },
            WAIT_OBJECT_0
        );
        ready.send(()).unwrap();
        finish.recv_timeout(Duration::from_secs(3)).unwrap();
        // Simulate a render thread exiting without releasing the lock.
    });
    started.recv().unwrap();
    let frame = Frame {
        flags: MENU | HUD,
        ..Default::default()
    };
    assert!(!bridge.publish_at(Some(game.0), &frame, now));
    assert!(!bridge.menu_ready());
    done.send(()).unwrap();
    owner.join().unwrap();
    assert!(bridge.publish_at(Some(game.0), &frame, now));
    assert!(!bridge.menu_ready());
    game.confirm_draw();
    assert_eq!(bridge.poll_at(Some(game.0), now), Some(game.0));
    assert!(bridge.menu_ready());
    assert_eq!(game.read().flags, MENU | HUD);
}
