//! The WASI layer on the host, over a directory: projects are its subdirectories and the SDK
//! is `target/sdk/stage` (T5's `stage.sh`), whose manifest the test writes. The two builds
//! run the real `rustc.wasm` and `wild.wasm`, so they are ignored by default:
//! `cargo test -p wasirt --release --test host -- --ignored --nocapture` (docs/Commands.md).
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Instant;
use wasirt::{E_INVAL, E_IO, E_NOENT, E_RIGHTS, Src, Sys, Wasi};

struct Host {
    root: PathBuf,
    sdk: PathBuf,
    /// The only project a confined process may reach; None: any.
    confine: Option<Vec<u8>>,
    open: Vec<Option<(PathBuf, bool)>>,
    log: std::rc::Rc<std::cell::RefCell<Vec<String>>>,
}

fn s(b: &[u8]) -> &str {
    std::str::from_utf8(b).unwrap()
}

impl Host {
    fn proj(&self, path: &[u8], change: bool) -> Result<PathBuf, i64> {
        let (p, name) = s(path).split_once('/').ok_or(E_INVAL)?;
        if self.confine.as_ref().is_some_and(|c| c != p.as_bytes()) {
            return Err(E_RIGHTS);
        }
        let dir = self.root.join(p);
        if change && !dir.is_dir() {
            return Err(E_NOENT);
        }
        Ok(dir.join(name))
    }

    fn handle(&mut self, p: PathBuf, write: bool) -> u64 {
        self.open.push(Some((p, write)));
        self.open.len() as u64
    }
}

impl Sys for Host {
    fn read(&mut self, path: &[u8]) -> Result<Vec<u8>, i64> {
        fs::read(self.proj(path, false)?).map_err(|_| E_NOENT)
    }
    fn create(&mut self, path: &[u8]) -> Result<u64, i64> {
        let p = self.proj(path, true)?;
        Ok(self.handle(p, true))
    }
    fn commit(&mut self, h: u64, data: &[u8]) -> Result<(), i64> {
        let (p, _) = self.open[h as usize - 1].take().ok_or(E_IO)?;
        fs::write(p, data).map_err(|_| E_IO)
    }
    fn remove(&mut self, path: &[u8]) -> Result<(), i64> {
        fs::remove_file(self.proj(path, true)?).map_err(|_| E_NOENT)
    }
    fn rename(&mut self, from: &[u8], to: &[u8]) -> Result<(), i64> {
        fs::rename(self.proj(from, true)?, self.proj(to, true)?).map_err(|_| E_NOENT)
    }
    fn list(&mut self, project: &[u8]) -> Result<Vec<Vec<u8>>, i64> {
        let dir = self.proj(&[project, b"/x"].concat(), false)?;
        let dir = dir.parent().unwrap();
        Ok(fs::read_dir(dir)
            .map_err(|_| E_NOENT)?
            .map(|e| e.unwrap().file_name().into_encoded_bytes())
            .collect())
    }
    fn sdk_open(&mut self, path: &[u8]) -> Result<u64, i64> {
        let p = match path {
            b"Manifest.TXT" => self.root.join("Manifest.TXT"),
            _ => self.sdk.join(s(path)),
        };
        if !p.is_file() {
            return Err(E_NOENT);
        }
        Ok(self.handle(p, false))
    }
    fn sdk_read(&mut self, h: u64, off: u64, buf: &mut [u8]) -> Result<usize, i64> {
        use std::io::{Read, Seek, SeekFrom};
        let (p, _) = self.open[h as usize - 1].clone().ok_or(E_IO)?;
        let mut f = fs::File::open(p).map_err(|_| E_IO)?;
        f.seek(SeekFrom::Start(off)).map_err(|_| E_IO)?;
        let n = buf.len().min(wasirt::READ_MAX);
        f.read(&mut buf[..n]).map_err(|_| E_IO)
    }
    fn close(&mut self, h: u64) {
        self.open[h as usize - 1] = None;
    }
    fn output(&mut self, _fd: u32, bytes: &[u8]) {
        eprint!("{}", String::from_utf8_lossy(bytes));
    }
    fn now(&mut self, _realtime: bool) -> u64 {
        let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
        t.unwrap().as_nanos() as u64
    }
    fn note(&mut self, text: &[u8]) {
        self.log
            .borrow_mut()
            .push(String::from_utf8_lossy(text).into_owned());
    }
}

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .into()
}

/// Writes a `Manifest.TXT` of the stage into `root` (the stage itself must stay as `mksdk.py`
/// wants it); digests are not checked by the runtime. Returns the stage.
fn stage(root: &Path) -> PathBuf {
    let st = repo().join("target/sdk/stage");
    let mut lines = Vec::new();
    fn walk(d: &Path, base: &Path, out: &mut Vec<String>) {
        for e in fs::read_dir(d).unwrap() {
            let p = e.unwrap().path();
            if p.is_dir() {
                walk(&p, base, out);
            } else if p.file_name().unwrap() != "Manifest.TXT" {
                let rel = p
                    .strip_prefix(base)
                    .unwrap()
                    .to_str()
                    .unwrap()
                    .replace('\\', "/");
                out.push(format!(
                    "{} {} {rel}",
                    "0".repeat(64),
                    fs::metadata(&p).unwrap().len()
                ));
            }
        }
    }
    walk(&st, &st, &mut lines);
    lines.sort_by(|a, b| {
        a[66..]
            .split_once(' ')
            .unwrap()
            .1
            .cmp(b[66..].split_once(' ').unwrap().1)
    });
    fs::write(
        root.join("Manifest.TXT"),
        format!("TempleOS SDK 1\n{}\n", lines.join("\n")),
    )
    .unwrap();
    st
}

fn host(name: &str, confine: Option<&str>) -> (Host, std::rc::Rc<std::cell::RefCell<Vec<String>>>) {
    let root = repo().join("target/wasirt-host").join(name);
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(root.join("p")).unwrap();
    let log = std::rc::Rc::default();
    let h = Host {
        sdk: stage(&root),
        root,
        confine: confine.map(|c| c.as_bytes().to_vec()),
        open: Vec::new(),
        log: std::rc::Rc::clone(&log),
    };
    (h, log)
}

fn args(a: &str) -> Vec<Vec<u8>> {
    a.split_whitespace()
        .map(|s| s.as_bytes().to_vec())
        .collect()
}

const RUSTC: &str = "rustc --edition 2024 --target x86_64-unknown-none -C code-model=small \
    -C relocation-model=pie -C panic=abort -C opt-level=1 -C strip=debuginfo \
    --sysroot /src/tools/sdk/sysroot --crate-type staticlib";
const WILD: &str = "wild -m elf_x86_64 -u _start --as-needed -Bstatic --eh-frame-hdr -z noexecstack \
    --gc-sections -pie -z relro -z now --strip-debug --entry=_start --no-dynamic-linker";

/// Builds `src` (in `dir` of the repository) into the project's `out` with both modules.
fn build(name: &str, dir: &str, src: &str, more: &[(&str, &str)], out: &str) {
    let (h, _) = host(name, Some("p"));
    let root = h.root.join("p");
    let mut mounts = vec![
        (
            format!("/src/{dir}").into_bytes(),
            Src::Project(b"p".to_vec()),
        ),
        (b"/src/tools/sdk".to_vec(), Src::Sdk(Vec::new())),
    ];
    fs::copy(repo().join(dir).join(src), root.join(src)).unwrap();
    for (d, f) in more {
        fs::copy(repo().join(d).join(f), root.join(f)).unwrap();
        mounts.push((
            format!("/src/{d}").into_bytes(),
            Src::Project(b"p".to_vec()),
        ));
    }
    let mut w = Wasi::new(Box::new(h), mounts).unwrap();
    let t = Instant::now();
    let wasm = w.load(b"/src/tools/sdk/rustc.wasm").unwrap();
    let mut a = args(RUSTC);
    a.extend(args(&format!("-o /tmp/{out}.a /src/{dir}/{src}")));
    let (mut w, r) = w.run(wasm, a, Vec::new());
    eprintln!("{name}: rustc {r:?} in {:?}", t.elapsed());
    assert_eq!(r, Ok(0));
    let t = Instant::now();
    let wasm = w.load(b"/src/tools/sdk/wild.wasm").unwrap();
    let mut a = args(WILD);
    a.extend(args(&format!("/tmp/{out}.a -o /src/{dir}/{out}")));
    let (_, r) = w.run(wasm, a, Vec::new());
    eprintln!("{name}: wild {r:?} in {:?}", t.elapsed());
    assert_eq!(r, Ok(0));
    let image = fs::read(root.join(out)).unwrap();
    klib::elf::check_app(&image[..]).unwrap();
    // Nothing but the sources and the image reached the project.
    let mut names: Vec<_> = fs::read_dir(&root)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    let mut want: Vec<String> = [src, out].iter().map(|s| s.to_string()).collect();
    want.extend(more.iter().map(|(_, f)| f.to_string()));
    want.sort();
    assert_eq!(names, want);
}

#[test]
#[ignore]
fn builds_hello() {
    build("hello", "tools/fixtures/ad8", "hello.rs", &[], "Hello.ELF");
}

#[test]
#[ignore]
fn builds_files() {
    build(
        "files",
        "tools/apps",
        "files.rs",
        &[
            ("klib/src/shell", "mod.rs"),
            ("klib/src/shell", "expand.rs"),
        ],
        "Files.ELF",
    );
}

#[test]
#[ignore]
fn confined_reads_nothing_outside() {
    let (h, log) = host("confined", Some("p"));
    fs::create_dir_all(h.root.join("q")).unwrap();
    fs::write(h.root.join("q/x.rs"), "fn main() {}").unwrap();
    let mounts = vec![
        (b"/q".to_vec(), Src::Project(b"q".to_vec())),
        (b"/sdk".to_vec(), Src::Sdk(Vec::new())),
    ];
    let mut w = Wasi::new(Box::new(h), mounts).unwrap();
    let wasm = w.load(b"/sdk/rustc.wasm").unwrap();
    let (_, r) = w.run(
        wasm,
        args("rustc --sysroot /sdk/sysroot /q/x.rs"),
        Vec::new(),
    );
    assert_eq!(r, Ok(1));
    assert!(
        log.borrow().iter().any(|l| l == "wasirt: q/x.rs: E_RIGHTS"),
        "{log:?}"
    );
}
