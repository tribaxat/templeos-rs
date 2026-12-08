//! Pure, allocation-free version-1 wire formatter. Serial port ownership stays in serial.rs.
use core::fmt::{self, Write};

fn token(text: &str) -> bool {
    (1..=64).contains(&text.len())
        && text
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"_.:-".contains(&c))
}

/// Validate before writing anything. A leading LF isolates the frame from unfinished legacy text.
pub fn write(out: &mut impl Write, kind: &str, fields: &[&str]) -> fmt::Result {
    let valid = match (kind, fields) {
        ("ready", [stage]) => token(stage),
        ("test", [name, outcome]) => token(name) && ["pass", "fail", "skip"].contains(outcome),
        ("diagnostic", [level, code, message]) => {
            ["info", "warning", "error"].contains(level)
                && token(code)
                && (1..=512).contains(&message.len())
                && message.bytes().all(|c| (32..=126).contains(&c))
        }
        _ => false,
    };
    if !valid {
        return Err(fmt::Error);
    }
    write!(out, "\n@TOS-EVENT\t1\t{kind}")?;
    for field in fields {
        write!(out, "\t{field}")?;
    }
    writeln!(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_wire_bytes_and_bounds() {
        let mut out = String::new();
        write(&mut out, "ready", &["prompt"]).unwrap();
        write(&mut out, "diagnostic", &["info", "test.start", "Test"]).unwrap();
        write(&mut out, "test", &["Test", "fail"]).unwrap();
        assert_eq!(
            out,
            "\n@TOS-EVENT\t1\tready\tprompt\n\n@TOS-EVENT\t1\tdiagnostic\tinfo\ttest.start\tTest\n\n@TOS-EVENT\t1\ttest\tTest\tfail\n"
        );
        let name = "a".repeat(64);
        let message = "~".repeat(512);
        out.clear();
        write(&mut out, "diagnostic", &["error", &name, &message]).unwrap();
        assert!(out.len() < 1024);
    }

    #[test]
    fn invalid_fields_write_nothing() {
        for (kind, fields) in [
            ("ready", vec![""]),
            ("ready", vec!["with space"]),
            ("ready", vec!["a"; 2]),
            ("test", vec!["Test", "start"]),
            ("diagnostic", vec!["fatal", "code", "message"]),
            ("diagnostic", vec!["info", "code", "injected\nline"]),
            ("diagnostic", vec!["info", "code", "\u{e9}"]),
            ("command", vec!["reboot"]),
        ] {
            let mut out = String::new();
            assert!(write(&mut out, kind, &fields).is_err());
            assert!(out.is_empty());
        }
        for length in [65, 1024] {
            let mut out = String::new();
            assert!(write(&mut out, "ready", &[&"a".repeat(length)]).is_err());
            assert!(out.is_empty());
        }
        let mut out = String::new();
        assert!(write(&mut out, "diagnostic", &["info", "code", &"x".repeat(513)]).is_err());
        assert!(out.is_empty());
    }
}
