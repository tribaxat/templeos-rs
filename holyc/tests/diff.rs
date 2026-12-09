//! The differential test (Track-D-Back-End.md 7): each `tests/diff/Name.HC` is compiled
//! and run with the mock kernel, and what it prints is compared with `Name.txt`, the
//! output of the original on the reference machine (`tools/scripts/diff_ref.py`).
//! `DIFF=Name` runs one program. The host support is for Windows on x86-64 (decision D9).
#![cfg(all(windows, target_arch = "x86_64"))]
mod host;

use std::path::Path;

#[test]
fn differential() {
    let Some(root) = host::root() else {
        eprintln!("skipped: extracted/TempleOS is missing; run tools/scripts/redsea_extract.py");
        return;
    };
    // Generated code runs on this thread's stack; give it room.
    let t = std::thread::Builder::new().stack_size(64 << 20);
    t.spawn(move || run_all(&root)).unwrap().join().unwrap();
}

fn run_all(root: &Path) {
    let mut p = host::system(root);
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/diff");
    let only = std::env::var("DIFF").ok();
    let mut names: Vec<_> = std::fs::read_dir(&dir)
        .unwrap()
        .filter_map(|e| {
            let n = e.ok()?.file_name().into_string().ok()?;
            Some(n.strip_suffix(".HC")?.to_string())
        })
        .filter(|n| only.as_deref().is_none_or(|o| o == n))
        .collect();
    names.sort();
    let mut failed = Vec::new();
    // Kernel functions programs called that the mock kernel lacks (Track-D 4.8).
    let mut gaps = std::collections::BTreeSet::new();
    for name in &names {
        // Printed first: a fault outside generated code ends the process.
        eprintln!("diff: {name}");
        let src = std::fs::read(dir.join(format!("{name}.HC"))).unwrap();
        let (out, ended) = host::run(&mut p, &format!("/Home/{name}.HC"), &src);
        gaps.extend(
            ended
                .iter()
                .filter_map(|e| e.strip_prefix("unbound ").map(String::from)),
        );
        // What this build printed, for comparing by hand.
        let outs = Path::new(env!("CARGO_TARGET_TMPDIR")).join("diff");
        std::fs::create_dir_all(&outs).unwrap();
        std::fs::write(outs.join(format!("{name}.out")), &out).unwrap();
        let Ok(want) = std::fs::read(dir.join(format!("{name}.txt"))) else {
            failed.push(format!(
                "{name}: no reference output; run tools/scripts/diff_ref.py; ended: {ended:?}"
            ));
            continue;
        };
        if out != want || !ended.is_empty() {
            let line = out
                .split(|&c| c == b'\n')
                .zip(want.split(|&c| c == b'\n'))
                .position(|(a, b)| a != b)
                .unwrap_or(0);
            let show = |b: &[u8]| {
                let l = b.split(|&c| c == b'\n').nth(line).unwrap_or(b"");
                String::from_utf8_lossy(l).into_owned()
            };
            failed.push(format!(
                "{name}: line {}: got {:?}, want {:?}; ended: {ended:?}",
                line + 1,
                show(&out),
                show(&want)
            ));
        }
    }
    if !gaps.is_empty() {
        eprintln!("unbound kernel functions: {gaps:?}");
    }
    for f in &failed {
        eprintln!("FAIL {f}");
    }
    assert!(
        failed.is_empty(),
        "{} of {} programs differ",
        failed.len(),
        names.len()
    );
}

/// `LIST` prints what it listed before an assembly error, as 5.03 does: for this line it
/// printed `90 ` and then `Missing expression at "}"`.
#[test]
fn asm_list_before_error() {
    let Some(root) = host::root() else { return };
    let t = std::thread::Builder::new().stack_size(64 << 20);
    t.spawn(move || {
        let mut p = host::system(&root);
        let (out, ended) = host::run(&mut p, "/LstErr.HC", b"asm { LIST NOP MOV RAX, }\n");
        assert_eq!(String::from_utf8_lossy(&out), "90 ");
        assert!(
            ended.iter().any(|e| e.contains("Missing expression")),
            "{ended:?}"
        );
    })
    .unwrap()
    .join()
    .unwrap();
}
