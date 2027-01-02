use super::*;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{VK_A, VK_F4, VK_F8, VK_F9, VK_F12, VK_F23};

const TEST_ID: i32 = 27;
const TEST_CHORD: Chord = Chord {
    modifiers: Modifiers::CtrlAltShift,
    key: VK_F23,
};

fn message() -> MSG {
    MSG {
        message: WM_HOTKEY,
        wParam: TEST_ID as usize,
        lParam: ((u32::from(TEST_CHORD.key) << 16) | TEST_CHORD.modifiers.mask()) as isize,
        ..Default::default()
    }
}

fn held(key: u16) -> bool {
    matches!(key, VK_CONTROL | VK_MENU | VK_SHIFT | VK_F23)
}

#[test]
fn posted_message_alone_cannot_trigger_an_action() {
    let msg = message();
    assert!(!matches_press(&msg, TEST_ID, TEST_CHORD, false, |_| false));
    assert!(!matches_press(&msg, TEST_ID, TEST_CHORD, true, held));
    for missing in [VK_CONTROL, VK_MENU, VK_SHIFT, VK_F23] {
        assert!(!matches_press(&msg, TEST_ID, TEST_CHORD, false, |k| k
            != missing
            && held(k)));
    }
    assert!(!matches_press(&msg, TEST_ID, TEST_CHORD, false, |k| k
        == VK_LWIN
        || held(k)));
}

#[test]
fn shortcut_age_includes_time_waiting_in_both_queues() {
    let tick = u64::from(u32::MAX) + 101;
    let stamp = u32::MAX - 99;
    let press = press_time(tick, stamp).unwrap();
    assert_eq!(press, tick - 200);
    assert!(press_time(tick + MAX_DELAY_MS, stamp).is_none());
    let pending = Pending::default();
    assert!(pending.set(press));
    assert!(!pending.take(|| tick + MAX_DELAY_MS - 100));
}

#[test]
fn a_late_press_is_dropped_and_the_newest_one_counts() {
    let pending = Pending::default();
    assert!(!pending.take(|| 50));
    assert!(pending.set(100));
    assert!(pending.take(|| 100 + MAX_DELAY_MS));
    assert!(!pending.take(|| 100));
    assert!(pending.set(100));
    assert!(!pending.take(|| 101 + MAX_DELAY_MS));
    assert!(pending.set(100));
    assert!(!pending.set(5000));
    assert!(pending.take(|| 5001));
    // The clock starts at 0 when Windows starts.
    assert!(pending.set(0));
    assert!(pending.take(|| 1));
}

#[test]
fn only_the_exact_registration_can_match() {
    only_exact(|msg| matches_press(msg, TEST_ID, TEST_CHORD, false, held));
    // The same checks apply when an elevated window hides the keys.
    only_exact(|msg| matches_message(msg, TEST_ID, TEST_CHORD, false));
    assert!(!matches_message(&message(), TEST_ID, TEST_CHORD, true));
}

fn only_exact(accepts: impl Fn(&MSG) -> bool) {
    let mut msg = message();
    assert!(accepts(&msg));
    msg.lParam |= MOD_NOREPEAT as isize;
    assert!(accepts(&msg));
    msg.lParam ^= MOD_CONTROL as isize;
    assert!(!accepts(&msg));
    for msg in [
        MSG {
            message: WM_PAINT,
            ..message()
        },
        MSG {
            hwnd: std::ptr::dangling_mut(),
            ..message()
        },
        MSG {
            wParam: TEST_ID as usize + 1,
            ..message()
        },
        MSG {
            lParam: message().lParam ^ (1 << 16),
            ..message()
        },
        MSG {
            lParam: message().lParam | isize::MIN,
            ..message()
        },
    ] {
        assert!(!accepts(&msg));
    }
}

#[test]
fn rejects_reserved_unsafe_and_unknown_combinations() {
    use Modifiers::*;
    for (modifiers, key) in [
        (Alt, VK_F4),
        (CtrlShift, VK_F8),
        (CtrlShift, VK_F9),
        (AltShift, VK_F12),
        (CtrlAlt, VK_A),
        (Alt, 0),
        (CtrlShift, u16::MAX),
    ] {
        assert!(Chord { modifiers, key }.conflict().is_some());
    }
    assert!(Chord::MENU.conflict().is_some());
    assert_eq!(TEST_CHORD.conflict(), None);
    assert_eq!(TEST_CHORD.to_string(), "Ctrl+Alt+Shift+F23");
}
