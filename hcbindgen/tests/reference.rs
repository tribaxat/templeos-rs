//! Checks hcbindgen's layouts against the original system and against rustc.
use std::path::{Path, PathBuf};

fn root() -> Option<PathBuf> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../extracted/TempleOS");
    if !root.exists() {
        eprintln!("skipped: {} is missing", root.display());
        return None;
    }
    Some(root)
}

fn kernel_a(root: &Path) -> holyc::prs::Prs<'static> {
    let mut p = hcbindgen::parser(root);
    if let Err(e) = p.file("/Kernel/KernelA.HH") {
        panic!("{}:{}: {}", e.file, e.line, e.msg);
    }
    p
}

/// `ref_layouts.txt` is what `ref_layouts.HC` printed on the reference machine
/// (`tools/scripts/tos_ref.py run`): each class's size, then each of its own members'
/// name, offset and size.
#[test]
fn layouts_match_reference_machine() {
    let Some(root) = root() else { return };
    let p = kernel_a(&root);
    let s = &p.syms;
    let mut classes = 0;
    let mut members: Vec<(String, i64, i64)> = Vec::new();
    let mut check = |class: &Option<(String, i64)>, members: &mut Vec<(String, i64, i64)>| {
        let Some((name, size)) = class else { return };
        let c = &s.classes[s
            .class_of(name.as_bytes())
            .unwrap_or_else(|| panic!("{name}"))];
        let ours: Vec<(String, i64, i64)> = c
            .members
            .iter()
            .map(|m| {
                (
                    String::from_utf8_lossy(&m.name).into_owned(),
                    m.offset,
                    m.size,
                )
            })
            .collect();
        assert_eq!((name, c.size), (name, *size), "size of {name}");
        assert_eq!(ours, *members, "members of {name}");
        members.clear();
        classes += 1;
    };
    let mut class = None;
    for line in include_str!("ref_layouts.txt").lines() {
        let f: Vec<&str> = line.split_whitespace().collect();
        match (line.starts_with(' '), &f[..]) {
            (true, [n, o, sz]) => {
                members.push((n.to_string(), o.parse().unwrap(), sz.parse().unwrap()))
            }
            (false, [n, sz]) => {
                check(&class, &mut members);
                class = Some((n.to_string(), sz.parse().unwrap()));
            }
            _ => {}
        }
    }
    check(&class, &mut members);
    assert_eq!(classes, 24);
}

/// `klib/src/hc.rs` is the current output for KernelA.HH. `klib` compiles it, so its size
/// and offset assertions hold. Regenerate it through a temporary file, because the build
/// of the generator reads the old one:
/// `cargo run -q -p hcbindgen -- extracted/TempleOS /Kernel/KernelA.HH > target/hc.rs`
#[test]
fn klib_bindings_are_current() {
    let Some(root) = root() else { return };
    let mut p = kernel_a(&root);
    let code = hcbindgen::generate(&mut p, "/Kernel/KernelA.HH");
    let file = include_str!("../../klib/src/hc.rs").replace("\r\n", "\n");
    assert!(code == file, "klib/src/hc.rs is stale");
}

/// `kernel/src/exports.rs` is the current output for `kernel/exports.txt`:
/// `cargo run -q -p hcbindgen -- exports extracted/TempleOS kernel/exports.txt`
#[test]
fn kernel_exports_are_current() {
    let Some(root) = root() else { return };
    let names = hcbindgen::export_names(include_str!("../../kernel/exports.txt"));
    let code = hcbindgen::exports(&root, &names).unwrap();
    let file = include_str!("../../kernel/src/exports.rs").replace("\r\n", "\n");
    assert!(code == file, "kernel/src/exports.rs is stale");
}

/// A `Bool` argument of an assembler function is tested in full, as `_BEQU` does
/// (`Kernel/KUtils.HC:95`); one of a HolyC function by its low byte.
#[test]
fn bool_arguments_follow_the_callee() {
    let Some(root) = root() else { return };
    let code = hcbindgen::exports(&root, &["BEqu", "Kill"]).unwrap();
    assert!(code.contains("a(1) as i64, a(2) != 0)"), "{code}");
    assert!(code.contains("a(1) as u8 != 0"), "{code}");
}
