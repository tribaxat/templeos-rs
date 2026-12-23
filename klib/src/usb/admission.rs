//! What the kernel lets USB reach (#809): the controllers a build approves, and the requests
//! that may go to a device. Both refuse what they do not name.
use super::transfer::Setup;

/// Whether `list` names this exact controller. The list holds `vendor:device:revision`
/// entries in hexadecimal with 4, 4 and 2 digits, separated by commas; an entry of another
/// form approves nothing.
pub fn approved(list: &str, vendor: u16, device: u16, revision: u8) -> bool {
    list.split(',')
        .filter_map(entry)
        .any(|e| e == (vendor, device, revision))
}

fn entry(text: &str) -> Option<(u16, u16, u8)> {
    if !text.bytes().all(|b| b.is_ascii_hexdigit() || b == b':') {
        return None;
    }
    let (vendor, rest) = text.split_once(':')?;
    let (device, revision) = rest.split_once(':')?;
    if (vendor.len(), device.len(), revision.len()) != (4, 4, 2) {
        return None;
    }
    Some((
        u16::from_str_radix(vendor, 16).ok()?,
        u16::from_str_radix(device, 16).ok()?,
        u8::from_str_radix(revision, 16).ok()?,
    ))
}

/// Whether `s` is a request the kernel may send to a device: reading a descriptor (of an
/// interface only the HID report descriptor) or the
/// device's status, choosing its configuration, and SET_PROTOCOL and SET_IDLE of a HID
/// interface. None of them carries data to the device, so none can change its firmware.
pub fn allowed(s: &Setup) -> bool {
    match (s.request_type, s.request) {
        (0x80, 6) => true,
        (0x81, 6) => s.value == 0x2200 && s.index <= 0xff,
        (0x80, 0) => (s.value, s.index, s.length) == (0, 0, 2),
        (0x00, 9) => s.value <= 0xff && (s.index, s.length) == (0, 0),
        (0x21, 0x0a) => s.index <= 0xff && s.length == 0,
        (0x21, 0x0b) => s.value <= 1 && s.index <= 0xff && s.length == 0,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hid;

    #[test]
    fn only_the_exact_controller_is_approved() {
        let list = "1022:43ee:00,1B36:000d:01";
        assert!(approved(list, 0x1022, 0x43ee, 0));
        assert!(approved(list, 0x1b36, 0xd, 1));
        for (v, d, r) in [
            (0x1022, 0x43ee, 1),
            (0x1022, 0x149c, 0),
            (0x1b36, 0x43ee, 0),
            (0, 0, 0),
        ] {
            assert!(!approved(list, v, d, r));
        }
        for bad in [
            "",
            ",",
            "1022:43ee",
            "1022:43ee:0",
            "1022:43ee:00:",
            "1022:43ee:00 ",
            "+022:43ee:00",
            "*",
        ] {
            assert!(!approved(bad, 0x1022, 0x43ee, 0), "{bad:?}");
        }
        assert!(approved("bad,1022:43ee:00", 0x1022, 0x43ee, 0));
    }

    fn setup(b: [u8; 8]) -> Setup {
        Setup {
            request_type: b[0],
            request: b[1],
            value: u16::from_le_bytes([b[2], b[3]]),
            index: u16::from_le_bytes([b[4], b[5]]),
            length: u16::from_le_bytes([b[6], b[7]]),
        }
    }

    #[test]
    fn only_requests_of_the_enumeration_are_allowed() {
        for b in [
            [0x80, 6, 0, 1, 0, 0, 18, 0],
            [0x80, 6, 0, 2, 0, 0, 0xff, 1],
            [0x80, 0, 0, 0, 0, 0, 2, 0],
            [0, 9, 1, 0, 0, 0, 0, 0],
            hid::get_report_descriptor(3, 79),
            hid::set_protocol(3, true),
            hid::set_protocol(3, false),
            hid::set_idle(3, 0),
        ] {
            assert!(allowed(&setup(b)), "{b:02x?}");
        }
        for b in [
            [0, 7, 0, 1, 0, 0, 18, 0],      // SET_DESCRIPTOR
            [1, 7, 0, 0x22, 0, 0, 18, 0],   // SET_DESCRIPTOR of a report descriptor
            [0x81, 6, 0, 0x23, 0, 0, 8, 0], // a physical descriptor
            [0, 3, 1, 0, 0, 0, 0, 0],       // SET_FEATURE
            [0, 5, 1, 0, 0, 0, 0, 0],       // SET_ADDRESS, which only the controller sends
            [1, 11, 1, 0, 0, 0, 0, 0],      // SET_INTERFACE
            [0x21, 9, 0, 2, 0, 0, 1, 0],    // SET_REPORT, output: the LEDs
            [0x21, 9, 0, 3, 0, 0, 64, 0],   // SET_REPORT, feature
            [0x21, 1, 0, 0, 0, 0, 16, 0],   // DFU_DNLOAD
            [0x21, 0xff, 0, 0, 0, 0, 0, 0], // mass storage reset
            [0x21, 0x0a, 0, 0, 0, 0, 8, 0], // SET_IDLE with data
            [0, 9, 1, 0, 0, 0, 8, 0],       // SET_CONFIGURATION with data
        ] {
            assert!(!allowed(&setup(b)), "{b:02x?}");
        }
        // No vendor request, in either direction and to any recipient.
        for kind in (0..=255u8).filter(|k| k >> 5 & 3 >= 2) {
            for request in 0..=255u8 {
                assert!(!allowed(&setup([kind, request, 0, 0, 0, 0, 0, 0])));
            }
        }
    }
}
