//! The time-zone line the Settings application sends (`klib::prefs`) is exactly what the
//! kernel's settings rule accepts (`desktop::settings`). Moved from `klib/src/prefs.rs` (D36).
use desktop::settings;
use klib::prefs::{MAX, MIN, line, parse_zone, read, zone};

#[test]
fn every_accepted_offset_round_trips() {
    let mut store = settings::Settings::default();
    for v in MIN..=MAX {
        let label = zone(v);
        assert_eq!(parse_zone(label.as_bytes()), Ok(v));
        let l = line(v);
        assert_eq!(read(l.as_bytes()), Some(v));
        // The kernel's rule accepts exactly what the application sends.
        assert_eq!(settings::parse(l.as_bytes()), Ok(v));
        assert_eq!(settings::text(v), l);
        store.offset = v;
        assert_eq!(store.read(b"").ok().as_deref().and_then(read), Some(v));
    }
}
