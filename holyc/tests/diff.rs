//! The differential test (Track-D-Back-End.md 7): each `tests/diff/Name.HC` is compiled
//! and run with the mock kernel, and what it prints is compared with `Name.txt`, the
//! output of the original on the reference machine (`tools/scripts/diff_ref.py`).
//! `DIFF=Name` runs one program. The host support is for Windows on x86-64 (decision D9).
#![cfg(all(windows, target_arch = "x86_64"))]
mod host;

use std::path::Path;
use std::sync::Mutex;

/// The host back end has one output buffer and one stub page: one test at a time.
static SERIAL: Mutex<()> = Mutex::new(());

#[test]
fn differential() {
    let _one = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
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
    let _one = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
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

/// Runs `src` with the next compiler output throwing `ch` (`Host::put`). `None` without the
/// extracted tree: the test is then skipped, as `differential` is.
fn with_put_throw(ch: u64, src: &'static [u8]) -> Option<(String, Vec<String>)> {
    let _one = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let Some(root) = host::root() else {
        eprintln!("skipped: extracted/TempleOS is missing; run tools/scripts/redsea_extract.py");
        return None;
    };
    let t = std::thread::Builder::new().stack_size(64 << 20);
    t.spawn(move || {
        let mut p = host::system(&root);
        *host::PUT_THROW.lock().unwrap() = Some(ch);
        let (out, ended) = host::run(&mut p, "/PutThrow.HC", src);
        *host::PUT_THROW.lock().unwrap() = None;
        (String::from_utf8_lossy(&out).into_owned(), ended)
    })
    .unwrap()
    .join()
    .map(Some)
    .unwrap()
}

/// An exception that `LIST` output throws ends the compile and reaches its owner once,
/// a bare `throw;` (0) included.
#[test]
fn asm_list_output_throw() {
    for ch in [0, 0x4B65794F7574] {
        let Some((out, ended)) = with_put_throw(ch, b"asm { LIST NOP NOP }\n\"next\n\";\n") else {
            return;
        };
        assert_eq!(out, "");
        assert_eq!(ended, [format!("thrown {ch:#X}")]);
    }
}

/// A service's output throw is thrown when the service returns, once: HolyC catches it and
/// goes on, and nothing is thrown again. A bare `throw;` (0) included.
#[test]
fn service_output_throw_caught_once() {
    let src = b"U0 F()\n{\n  try Print(\"x\");\n  catch {\"c %X\n\",Fs->except_ch;Fs->catch_except=TRUE;}\n}\nF;\n\"after\n\";\nF;\n";
    for ch in [0, 0x4B65794F7574] {
        let Some((out, ended)) = with_put_throw(ch, src) else {
            return;
        };
        assert_eq!(out, format!("c {ch:X}\nafter\nx"));
        assert!(ended.is_empty(), "{ended:?}");
    }
}

/// `Define` of a missing name prints a message and throws `UndefDef`; when that message's
/// output throws first, its exception is the one thrown.
#[test]
fn undefined_keeps_the_output_throw() {
    let src = b"U0 F()\n{\n  try Define(\"NoSuchDefine\");\n  catch {\"c %X\n\",Fs->except_ch;Fs->catch_except=TRUE;}\n}\nF;\n";
    let Some((out, ended)) = with_put_throw(0x4B65794F7574, src) else {
        return;
    };
    assert_eq!(out, "c 4B65794F7574\n");
    assert!(ended.is_empty(), "{ended:?}");
}
