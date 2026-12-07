//! The unassembler against the original: `tools/scripts/probes/UAsmRef.HC` runs `Ui` over
//! byte strings on the reference machine and prints one line per instruction
//! (`tests/ref/UAsm.txt`); the same strings are decoded here at the same address and the
//! lines compared. A branch target prints as `@offset` from the probe's buffer.
use holyc::sym::Syms;
use holyc::uasm::Tables;
use std::path::Path;

#[test]
fn matches_reference() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let Ok(ops) = std::fs::read(dir.join("../extracted/TempleOS/Compiler/OpCodes.DD")) else {
        return;
    };
    let mut syms = Syms::new();
    syms.load_opcodes(&ops).unwrap();
    let tables = Tables::new(&syms);
    let probe = std::fs::read_to_string(dir.join("../tools/scripts/probes/UAsmRef.HC")).unwrap();
    let reference = std::fs::read_to_string(dir.join("tests/ref/UAsm.txt")).unwrap();
    let mut want = reference.lines();
    let base = want.next().unwrap().strip_prefix("base=").unwrap();
    let base = u64::from_str_radix(base, 16).unwrap();
    let mut got = Vec::new();
    let strings = probe
        .lines()
        .filter_map(|l| l.strip_prefix("T(\"")?.strip_suffix("\");"));
    for (n, hex) in strings.enumerate() {
        let bytes: Vec<u8> = (0..hex.len() / 2)
            .map(|i| u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).unwrap())
            .collect();
        let mut p = 0;
        while p < bytes.len() {
            let rel = &mut |dst: u64| format!("@{:X}", dst.wrapping_sub(base)).into_bytes();
            let ins = tables.ui(&bytes[p..], base + p as u64, 64, rel);
            got.push(format!("{n:04}|{}", String::from_utf8_lossy(&ins.text)));
            p += ins.len;
        }
    }
    let want: Vec<&str> = want.collect();
    let bad: Vec<_> = got
        .iter()
        .zip(&want)
        .filter(|(g, w)| g.trim_end() != w.trim_end())
        .collect();
    for (g, w) in bad.iter().take(30) {
        eprintln!("got  {g}\nwant {w}");
    }
    assert_eq!(got.len(), want.len());
    assert!(
        bad.is_empty(),
        "{} of {} lines differ",
        bad.len(),
        want.len()
    );
}
