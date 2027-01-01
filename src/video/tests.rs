use super::*;

fn example() -> Snapshot {
    Snapshot {
        target: Target {
            driver: "621.47".into(),
            device: r"\\.\DISPLAY1".into(),
            id: 42,
            gpu: "NVIDIA GeForce RTX 3070".into(),
        },
        quality: Quality::checked(2, 5),
        hdr: Some(false),
        display: HdrDisplay::Ready,
        vsr_activity: Some(0),
        hdr_activity: Some(0),
        direct: true,
        can_disable_vsr: true,
    }
}

#[test]
fn avoid_video_hdr_on_older_or_unidentified_drivers() {
    assert!(!has_video_controls("545.84"));
    assert!(!has_video_controls("551.22"));
    assert!(!has_video_controls("unknown"));
    assert!(has_video_controls("551.23"));
    assert!(has_video_controls("621.47"));
    assert!(has_video_controls("1000.01"));
}

#[test]
fn reject_unrecognised_settings_and_non_rtx_adapters() {
    assert!(rtx("NVIDIA GeForce RTX 3070 Laptop GPU"));
    assert!(rtx("NVIDIA RTX A5000"));
    assert!(!rtx("NVIDIA GeForce GTX 1080 Ti"));
    assert!(!rtx("Other RTX GPU"));
    assert!(!rtx("NVIDIA GeForce RTXish"));
    assert_eq!(hdr_value(None), None);
    assert_eq!(hdr_value(Some(0)), Some(false));
    assert_eq!(hdr_value(Some(1)), Some(true));
    assert_eq!(hdr_value(Some(5)), Some(true));
    assert_eq!(hdr_value(Some(2)), None);
    assert_eq!(Quality::checked(0, 0), None);
    assert_eq!(Quality::checked(5, 4), None);
    assert_eq!(Quality::checked(1, 6), None);
    assert_eq!(Quality::checked(u32::MAX, 5), None);
}

#[test]
fn hdr_requires_an_active_hdr_display_but_can_always_be_switched_off() {
    for (connected, enabled, expected) in [
        (Some(1), Some(1), HdrDisplay::Ready),
        (Some(1), Some(0), HdrDisplay::Off),
        (Some(0), Some(0), HdrDisplay::Missing),
        (Some(0), Some(1), HdrDisplay::Unknown),
        (None, Some(1), HdrDisplay::Unknown),
    ] {
        let mut live = example();
        live.display = HdrDisplay::detect(connected, enabled);
        assert_eq!(live.display, expected);
        assert_eq!(
            example().validate(&live, Change::Hdr(true)).is_ok(),
            expected == HdrDisplay::Ready
        );
        assert!(example().validate(&live, Change::Quality(4)).is_ok());
        live.hdr = Some(true);
        assert!(live.validate(&live, Change::Hdr(false)).is_ok());
    }
}

#[test]
fn only_the_requested_setting_must_still_match() {
    let original = example();
    let mut other = original.clone();
    other.quality = Quality::checked(3, 5);
    other.vsr_activity = Some(3);
    assert!(original.validate(&other, Change::Quality(4)).is_err());
    assert!(original.validate(&other, Change::Hdr(true)).is_ok());
    other.hdr = Some(true);
    assert!(original.validate(&other, Change::Hdr(true)).is_err());
    assert!(original.verify(&other, Change::Hdr(true)).is_ok());
    assert!(original.verify(&other, Change::Quality(4)).is_err());
    other.target.id += 1;
    assert!(original.verify(&other, Change::Hdr(true)).is_err());
    other.hdr = Some(false);
    assert!(original.validate(&other, Change::Hdr(true)).is_err());
}

#[test]
fn auto_requires_driver_support_and_no_op_is_rejected() {
    let mut s = example();
    s.quality = Quality::checked(2, 4);
    assert!(s.validate(&s, Change::Quality(5)).is_err());
    assert!(s.validate(&s, Change::Quality(2)).is_err());
    assert!(s.validate(&s, Change::Quality(4)).is_ok());
    assert!(s.validate(&s, Change::Quality(0)).is_ok());
    s.can_disable_vsr = false;
    assert!(s.validate(&s, Change::Quality(0)).is_err());
}

#[test]
#[ignore = "read-only check with an active RTX display and NVIDIA driver"]
fn installed_driver() -> Result<()> {
    let snapshot = Snapshot::read()?;
    println!("{snapshot:#?}");
    Ok(())
}
