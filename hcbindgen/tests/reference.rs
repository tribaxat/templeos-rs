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

/// The generated Rust for KernelA.HH compiles, so its size and offset assertions hold.
#[test]
fn kernel_bindings_compile() {
    let Some(root) = root() else { return };
    let mut p = kernel_a(&root);
    let code = hcbindgen::generate(&mut p, "/Kernel/KernelA.HH");
    let dir = std::env::temp_dir().join(format!("hcbindgen-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let src = dir.join("kernel_a.rs");
    std::fs::write(&src, code).unwrap();
    let rustc = Path::new(env!("CARGO")).with_file_name("rustc");
    let out = std::process::Command::new(rustc)
        .args(["--edition", "2024", "--crate-type", "lib", "--out-dir"])
        .arg(&dir)
        .arg(&src)
        .output()
        .unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}
