//! Host tests of the layer: two hand-assembled modules through Wasmi, and the file system's
//! three kinds of directory over a fake system. `tests/host.rs` runs the real compiler.
extern crate std;
use super::*;
use alloc::rc::Rc;
use alloc::vec;
use core::cell::RefCell;
use std::collections::BTreeMap as Map;

/// A module importing `wasi_snapshot_preview1::sock_accept`, outside the recorded set, whose
/// `_start` calls it. `test_ad17_wasi.py` runs the same bytes in the guest (`tools/fixtures/ad17`).
pub const SOCK: &[u8] = &[
    0x00, 0x61, 0x73, 0x6D, 0x01, 0x00, 0x00, 0x00, // magic, version 1
    0x01, 0x0B, 0x02, 0x60, 0x00, 0x00, 0x60, 0x03, 0x7F, 0x7F, 0x7F, 0x01, 0x7F, // types
    0x02, 0x26, 0x01, 0x16, b'w', b'a', b's', b'i', b'_', b's', b'n', b'a', b'p', b's', b'h', b'o',
    b't', b'_', b'p', b'r', b'e', b'v', b'i', b'e', b'w', b'1', 0x0B, b's', b'o', b'c', b'k', b'_',
    b'a', b'c', b'c', b'e', b'p', b't', 0x00, 0x01, // import
    0x03, 0x02, 0x01, 0x00, // one function of type 0
    0x05, 0x03, 0x01, 0x00, 0x01, // one page of memory
    0x07, 0x13, 0x02, 0x06, b'_', b's', b't', b'a', b'r', b't', 0x00, 0x01, 0x06, b'm', b'e', b'm',
    b'o', b'r', b'y', 0x02, 0x00, // exports
    0x0A, 0x0D, 0x01, 0x0B, 0x00, 0x41, 0x00, 0x41, 0x00, 0x41, 0x00, 0x10, 0x00, 0x1A,
    0x0B, // sock_accept(0, 0, 0)
];

/// Writes `hi` to standard output with `fd_write` and exits 7 with `proc_exit`.
const HI: &[u8] = &[
    0x00, 0x61, 0x73, 0x6D, 0x01, 0x00, 0x00, 0x00, // magic, version 1
    0x01, 0x10, 0x03, 0x60, 0x00, 0x00, 0x60, 0x04, 0x7F, 0x7F, 0x7F, 0x7F, 0x01, 0x7F, 0x60, 0x01,
    0x7F, 0x00, // types
    0x02, 0x46, 0x02, 0x16, b'w', b'a', b's', b'i', b'_', b's', b'n', b'a', b'p', b's', b'h', b'o',
    b't', b'_', b'p', b'r', b'e', b'v', b'i', b'e', b'w', b'1', 0x08, b'f', b'd', b'_', b'w', b'r',
    b'i', b't', b'e', 0x00, 0x01, 0x16, b'w', b'a', b's', b'i', b'_', b's', b'n', b'a', b'p', b's',
    b'h', b'o', b't', b'_', b'p', b'r', b'e', b'v', b'i', b'e', b'w', b'1', 0x09, b'p', b'r', b'o',
    b'c', b'_', b'e', b'x', b'i', b't', 0x00, 0x02, // imports
    0x03, 0x02, 0x01, 0x00, // one function of type 0
    0x05, 0x03, 0x01, 0x00, 0x01, // one page of memory
    0x07, 0x13, 0x02, 0x06, b'_', b's', b't', b'a', b'r', b't', 0x00, 0x02, 0x06, b'm', b'e', b'm',
    b'o', b'r', b'y', 0x02, 0x00, // exports
    0x0A, 0x13, 0x01, 0x11, 0x00, 0x41, 0x01, 0x41, 0x00, 0x41, 0x01, 0x41, 0x08, 0x10, 0x00, 0x1A,
    0x41, 0x07, 0x10, 0x01, 0x0B, // fd_write(1, 0, 1, 8); proc_exit(7)
    0x0B, 0x18, 0x01, 0x00, 0x41, 0x00, 0x0B, 0x12, 0x10, 0x00, 0x00, 0x00, 0x02, 0x00, 0x00, 0x00,
    0, 0, 0, 0, 0, 0, 0, 0, b'h', b'i', // the iovec at 0 names "hi" at 16
];

#[derive(Default)]
struct Fake {
    replace_on_input: Option<Vec<u8>>,
    fail_commit: bool,
    input: Vec<Vec<u8>>,
    output_limit: Option<usize>,
    files: Map<Vec<u8>, Vec<u8>>,
    sdk: Map<Vec<u8>, Vec<u8>>,
    open: Vec<Vec<u8>>,
    out: Vec<u8>,
    notes: Vec<Vec<u8>>,
}

/// The fake, shared with the test after the runtime takes its box.
#[derive(Clone, Default)]
struct Shared(Rc<RefCell<Fake>>);

impl Sys for Shared {
    fn input(&mut self) -> Result<Vec<u8>, i64> {
        let mut f = self.0.borrow_mut();
        if let Some(image) = f.replace_on_input.take() {
            f.files.insert(b"p/db".to_vec(), image);
        }
        f.input.pop().ok_or(E_IO)
    }
    fn try_output(&mut self, fd: u32, bytes: &[u8]) -> Result<usize, i64> {
        let f = self.0.borrow();
        let n = f
            .output_limit
            .unwrap_or(usize::MAX)
            .saturating_sub(f.out.len())
            .min(bytes.len());
        drop(f);
        if n == 0 && !bytes.is_empty() {
            return Err(E_IO);
        }
        self.output(fd, &bytes[..n]);
        Ok(n)
    }
    fn read(&mut self, path: &[u8]) -> Result<Vec<u8>, i64> {
        if path.starts_with(b"other/") {
            return Err(E_RIGHTS);
        }
        self.0.borrow().files.get(path).cloned().ok_or(E_NOENT)
    }
    fn create(&mut self, path: &[u8]) -> Result<u64, i64> {
        let mut f = self.0.borrow_mut();
        f.open.push(path.to_vec());
        Ok(f.open.len() as u64)
    }
    fn commit(&mut self, h: u64, data: &[u8]) -> Result<(), i64> {
        let mut f = self.0.borrow_mut();
        if f.fail_commit {
            return Err(E_IO);
        }
        let p = f.open[h as usize - 1].clone();
        f.files.insert(p, data.to_vec());
        Ok(())
    }
    fn remove(&mut self, path: &[u8]) -> Result<(), i64> {
        self.0
            .borrow_mut()
            .files
            .remove(path)
            .map(|_| ())
            .ok_or(E_NOENT)
    }
    fn rename(&mut self, from: &[u8], to: &[u8]) -> Result<(), i64> {
        let mut f = self.0.borrow_mut();
        let d = f.files.remove(from).ok_or(E_NOENT)?;
        f.files.insert(to.to_vec(), d);
        Ok(())
    }
    fn list(&mut self, project: &[u8]) -> Result<Vec<Vec<u8>>, i64> {
        let pre = [project, b"/"].concat();
        let f = self.0.borrow();
        Ok(f.files
            .keys()
            .filter_map(|k| k.strip_prefix(&pre[..]))
            .map(<[u8]>::to_vec)
            .collect())
    }
    fn sdk_open(&mut self, path: &[u8]) -> Result<u64, i64> {
        let mut f = self.0.borrow_mut();
        if !f.sdk.contains_key(path) {
            return Err(E_NOENT);
        }
        f.open.push(path.to_vec());
        Ok(f.open.len() as u64)
    }
    fn sdk_read(&mut self, h: u64, off: u64, buf: &mut [u8]) -> Result<usize, i64> {
        let f = self.0.borrow();
        let d = &f.sdk[&f.open[h as usize - 1]];
        let at = (off as usize).min(d.len());
        let n = buf.len().min(d.len() - at).min(3); // short reads, as the kernel may give
        buf[..n].copy_from_slice(&d[at..at + n]);
        Ok(n)
    }
    fn close(&mut self, _h: u64) {}
    fn output(&mut self, _fd: u32, bytes: &[u8]) {
        self.0.borrow_mut().out.extend_from_slice(bytes);
    }
    fn now(&mut self, _realtime: bool) -> u64 {
        0
    }
    fn note(&mut self, text: &[u8]) {
        self.0.borrow_mut().notes.push(text.to_vec());
    }
}

fn setup() -> (Shared, Wasi) {
    let s = Shared::default();
    {
        let mut f = s.0.borrow_mut();
        f.sdk.insert(
            b"Manifest.TXT".to_vec(),
            b"TempleOS SDK 1\n# pin\nx 5 lib/a.rlib\nx 2 top\n".to_vec(),
        );
        f.sdk.insert(b"lib/a.rlib".to_vec(), b"hello".to_vec());
        f.sdk.insert(b"top".to_vec(), b"ok".to_vec());
        f.files.insert(b"p/m.rs".to_vec(), b"fn".to_vec());
        f.files.insert(b"p/hi.wasm".to_vec(), HI.to_vec());
    }
    let mounts = vec![
        (b"/src/app".to_vec(), Src::Project(b"p".to_vec())),
        (b"/src/sdk".to_vec(), Src::Sdk(Vec::new())),
        (b"/o".to_vec(), Src::Project(b"other".to_vec())),
    ];
    let w = Wasi::new(Box::new(s.clone()), mounts).unwrap();
    (s, w)
}

#[test]
fn runs_a_module_and_names_an_unrecorded_call() {
    let (s, mut w) = setup();
    let hi = w.load(b"/src/app/hi.wasm").unwrap();
    let (w, r) = w.run(hi, vec![b"hi".to_vec()], Vec::new());
    assert_eq!(r, Ok(7));
    assert_eq!(s.0.borrow().out, b"hi");
    let (_, r) = w.run(SOCK.to_vec(), vec![b"sock".to_vec()], Vec::new());
    let e = r.unwrap_err();
    assert!(
        e.contains("call outside the recorded set: wasi_snapshot_preview1::sock_accept"),
        "{e}"
    );
    let (_, r) = setup().1.run(b"\0asm\x02".to_vec(), Vec::new(), Vec::new());
    assert!(r.unwrap_err().starts_with("invalid module"));
}

#[test]
#[ignore = "prepare target/ad26 with test_ad26_wasi.py --fetch"]
fn sqlite_snapshot() {
    let wasm = std::fs::read("../target/ad26/sql.wasm").unwrap();
    let s = Shared::default();
    let run = |sql: &[u8], expected| {
        s.0.borrow_mut().out.clear();
        s.0.borrow_mut().input = vec![vec![], sql.to_vec()];
        let w = Wasi::project(Box::new(s.clone()), b"p").unwrap();
        let (_, status) = w.run(wasm.clone(), vec![b"sql".to_vec(), b"db".to_vec()], vec![]);
        assert_eq!(status, Ok(expected), "{:?}", s.0.borrow().out);
        core::mem::take(&mut s.0.borrow_mut().out)
    };
    let db = || s.0.borrow().files[&b"p/db"[..]].clone();
    run(b"create table t(x); insert into t values(42);\n", 0);
    let first = db();
    assert!(first.starts_with(b"SQLite format 3\0"));
    for ending in [&b""[..], b"\n"] {
        let mut batch = b"select sum(x) from t;".to_vec();
        batch.resize(4095, b' ');
        assert_eq!(run(&[&batch[..], ending].concat(), 0), b"42\n");
        let mut too_long = b"insert into t values(1);".to_vec();
        too_long.resize(4096, b' ');
        for invalid in [
            &b"insert into t values(2); select 42;\0ignored"[..],
            &too_long,
        ] {
            let input = [&b"insert into t values(3);\n"[..], invalid, ending].concat();
            assert!(run(&input, 6).is_empty());
            assert_eq!(db(), first);
        }
    }
    run(b"begin; insert into t values(1);\n", 8);
    assert_eq!(db(), first);
    s.0.borrow_mut().fail_commit = true;
    run(b"begin; insert into t values(1); commit;\n", 12);
    assert_eq!(db(), first);
    s.0.borrow_mut().fail_commit = false;
    run(b"insert into t values(2);\n", 0);
    assert_ne!(db(), first);
    s.0.borrow_mut().replace_on_input = Some(first.clone());
    run(b"insert into t values(3);\n", 10);
    assert_eq!(db(), first);
    assert_eq!(run(b"select 142;\n", 0), b"142\n");
    assert_eq!(run(b"select sum(x) from t;\n", 0), b"42\n");
    s.0.borrow_mut()
        .files
        .insert(b"p/db".to_vec(), b"bad".to_vec());
    run(b"select sum(x) from t;\n", 7);
    assert_eq!(db(), b"bad");
}

#[test]
fn project_sources_fail_closed_and_builds_repeat() {
    let mut project = Wasi::project(Box::new(Shared::default()), b"p").unwrap();
    let mut a = [0; 32];
    assert_eq!(project.random(&mut a), Err(EIO));
    assert_eq!(a, [0; 32]);
    assert_eq!(project.time(0), Err(EIO));
    assert_eq!(project.time(1), Err(EIO));
    assert_eq!(project.time(2), Err(ENOTSUP));
    assert_eq!(project.time(4), Err(EINVAL));
    let mut b = [0; 32];
    for out in [&mut a, &mut b] {
        Wasi::new(Box::new(Shared::default()), vec![])
            .unwrap()
            .random(out)
            .unwrap();
    }
    assert_ne!(a, [0; 32]);
    assert_eq!(a, b);
}

#[test]
fn project_root_and_limits() {
    let (s, _) = setup();
    for bad in [b"".as_slice(), b".", b"..", b"p/q", b"p\0q"] {
        assert!(Wasi::project(Box::new(s.clone()), bad).is_err());
    }
    let mut w = Wasi::project(Box::new(s.clone()), b"p").unwrap();
    for bad in [
        b"/hi.wasm".as_slice(),
        b"../p/hi.wasm",
        b"../other/m.rs",
        b"sdk/top",
    ] {
        assert!(w.load(bad).is_err());
    }
    let hi = w.load(b"./hi.wasm").unwrap();
    let (w, r) = w.run(hi, vec![], vec![]);
    assert_eq!(r, Ok(7));
    assert_eq!(s.0.borrow().out, b"hi");
    let (w, r) = w.run(SOCK.to_vec(), vec![], vec![]);
    assert!(
        r.unwrap_err()
            .contains("wasi_snapshot_preview1::sock_accept")
    );

    // A one-page memory, _start growing it by 1024 pages (64 MiB).
    let grow = b"\0asm\x01\0\0\0\x01\x04\x01\x60\0\0\x03\x02\x01\0\
                 \x05\x03\x01\0\x01\x07\x0a\x01\x06_start\0\0\
                 \x0a\x0a\x01\x08\0\x41\x80\x08\x40\0\x1a\x0b";
    let (w, r) = w.run(grow.to_vec(), vec![], vec![]);
    assert!(r.unwrap_err().contains("growth operation limited"));
    // Instantiation itself must enforce the same limit.
    let large = b"\0asm\x01\0\0\0\x05\x04\x01\0\x81\x08";
    let (w, r) = w.run(large.to_vec(), vec![], vec![]);
    assert!(r.unwrap_err().starts_with("instantiation:"));
    assert_eq!(w.run(HI.to_vec(), vec![], vec![]).1, Ok(7));
}

#[test]
fn project_file_boundaries() {
    let (s, _) = setup();
    let mut w = Wasi::project(Box::new(s.clone()), b"p").unwrap();
    let root = w.open(b"/".to_vec(), O_DIRECTORY, 0, 0).unwrap() as i32;
    for path in [b"../other/mark".as_slice(), b"/other/mark", b"../p/m.rs"] {
        assert_eq!(
            w.path(&mut path.to_vec(), root, 0, path.len() as u32),
            Err(ENOTCAPABLE)
        );
    }
    let mut path = *b"m.rs";
    let p = w.path(&mut path, root, 0, 4).unwrap();
    let file = w.open(p, O_TRUNC, RIGHT_FD_WRITE, 0).unwrap() as i32;
    w.fd(file).unwrap().pos = 4 << 20;
    assert_eq!(w.write(file, b"x"), Err(ENOSPC));
    w.fd(file).unwrap().pos = 0;
    assert_eq!(w.write(file, b"new"), Ok(3));
    assert_eq!(w.set_size(file, (4 << 20) + 1), Err(ENOSPC));
    assert_eq!(w.fd(file).unwrap().pos, 3);
    assert!(matches!(w.size(file), Ok(Kind::File(3))));
    assert_eq!(w.set_size(file, 4 << 20), Ok(()));
    assert!(matches!(w.size(file), Ok(Kind::File(4_194_304))));
    assert_eq!(w.set_size(file, 3), Ok(()));
    assert_eq!(s.0.borrow().files[b"p/m.rs".as_slice()], b"fn");
    w.close(file).unwrap();
    assert_eq!(s.0.borrow().files[b"p/m.rs".as_slice()], b"new");
}

#[test]
fn project_append_progress() {
    let (s, _) = setup();
    let mut w = Wasi::project(Box::new(s.clone()), b"p").unwrap();
    let file = w
        .open(b"/m.rs".to_vec(), O_TRUNC, RIGHT_FD_WRITE, FD_APPEND)
        .unwrap() as i32;
    let mut m = *b"abcd";
    let buffers = vec![(0, 2), (2, 2)];
    assert_eq!(w.writev(file, &mut m, buffers.clone()), Ok(4));
    assert_eq!(w.fd(file).unwrap().pos, 4);

    let cap = 4 << 20;
    w.set_size(file, cap - 3).unwrap();
    assert_eq!(w.writev(file, &mut m, buffers), Ok(2));
    assert_eq!(w.fd(file).unwrap().pos, (cap - 1) as u64);
    w.fd(file).unwrap().pos = 1;
    assert_eq!(w.writev(file, &mut m, vec![(2, 2)]), Err(ENOSPC));
    assert_eq!(w.fd(file).unwrap().pos, 1);
    assert_eq!(w.write(file, b"!"), Ok(1));
    assert_eq!(w.fd(file).unwrap().pos, cap as u64);
    w.close(file).unwrap();
    let f = s.0.borrow();
    let data = &f.files[b"p/m.rs".as_slice()];
    assert_eq!(&data[..4], b"abcd");
    assert_eq!(&data[cap as usize - 3..], b"ab!");
}

#[test]
fn empty_append_before_cap_error() {
    let (s, _) = setup();
    let mut w = Wasi::project(Box::new(s.clone()), b"p").unwrap();
    let file = w
        .open(b"/m.rs".to_vec(), O_TRUNC, RIGHT_FD_WRITE, FD_APPEND)
        .unwrap() as i32;
    let cap = 4 << 20;
    w.set_size(file, cap - 1).unwrap();
    assert_eq!(w.write(file, b"!"), Ok(1));
    w.fd(file).unwrap().pos = 1;
    let mut m = *b"x";
    assert_eq!(w.writev(file, &mut m, vec![(0, 0), (0, 1)]), Err(ENOSPC));
    assert_eq!(w.fd(file).unwrap().pos, 1);
    w.close(file).unwrap();
    let f = s.0.borrow();
    let data = &f.files[b"p/m.rs".as_slice()];
    assert_eq!(data.len(), cap as usize);
    assert_eq!(data.last(), Some(&b'!'));
    assert!(data[..data.len() - 1].iter().all(|&byte| byte == 0));
}

#[test]
fn empty_write_past_eof() {
    let (s, _) = setup();
    let mut w = Wasi::project(Box::new(s.clone()), b"p").unwrap();
    let file = w
        .open(b"/m.rs".to_vec(), O_TRUNC, RIGHT_FD_WRITE, 0)
        .unwrap() as i32;
    assert_eq!(w.write(file, b"abc"), Ok(3));
    w.fd(file).unwrap().pos = 9;
    assert_eq!(w.writev(file, &mut [], vec![(0, 0)]), Ok(0));
    assert_eq!(w.fd(file).unwrap().pos, 9);
    assert!(matches!(w.size(file), Ok(Kind::File(3))));
    w.close(file).unwrap();
    assert_eq!(s.0.borrow().files[b"p/m.rs".as_slice()], b"abc");
    assert_eq!(w.write(file, b""), Err(EBADF));
}

#[test]
fn stream_buffers_checked_before_io() {
    // Forward four i32 arguments to each import and return its errno.
    let wasm = b"\0asm\x01\0\0\0\x01\x09\x01\x60\x04\x7f\x7f\x7f\x7f\x01\x7f\
                 \x02\x44\x02\x16wasi_snapshot_preview1\x07fd_read\0\0\
                 \x16wasi_snapshot_preview1\x08fd_write\0\0\
                 \x03\x03\x02\0\0\x05\x03\x01\0\x01\
                 \x07\x19\x03\x04read\0\x02\x05write\0\x03\x06memory\x02\0\
                 \x0a\x1b\x02\x0c\0\x20\0\x20\x01\x20\x02\x20\x03\x10\0\x0b\
                 \x0c\0\x20\0\x20\x01\x20\x02\x20\x03\x10\x01\x0b";
    let (s, w) = project_streams();
    s.0.borrow_mut().input.push(b"xy".to_vec());
    let engine = Engine::default();
    let module = Module::new(&engine, wasm).unwrap();
    let mut store = Store::new(&engine, w);
    let instance = instantiate(&engine, &module, &mut store).unwrap();
    let memory = instance.get_memory(&store, "memory").unwrap();
    let m = memory.data_mut(&mut store);
    for (at, value) in [(0, 20), (4, 1), (8, 65535), (12, 2)] {
        put32(m, at, value).unwrap();
    }
    for (fd, name, queued) in [(0, "read", 1), (1, "write", 0)] {
        let call = instance
            .get_typed_func::<(i32, i32, i32, i32), i32>(&store, name)
            .unwrap();
        for (n, out) in [(1, 65533), (2, 16)] {
            assert_eq!(
                call.call(&mut store, (fd, 0, n, out)).unwrap(),
                i32::from(EFAULT)
            );
            assert_eq!(s.0.borrow().input.len(), queued);
            assert!(s.0.borrow().out.is_empty());
        }
        assert_eq!(call.call(&mut store, (fd, 0, 1, 16)).unwrap(), 0);
        assert_eq!(get32(memory.data_mut(&mut store), 16), Ok(1));
    }
    assert_eq!(s.0.borrow().out, b"x");
}

fn project_streams() -> (Shared, Wasi) {
    let (s, _) = setup();
    let mut w = Wasi::project(Box::new(s.clone()), b"p").unwrap();
    for obj in [Obj::Stdin(Vec::new()), Obj::Out(1), Obj::Out(2)] {
        w.fds.push(Some(Fd {
            obj,
            path: vec![],
            pos: 0,
            append: false,
            write: true,
        }));
    }
    (s, w)
}

#[test]
fn project_stream_progress() {
    let (s, mut w) = project_streams();
    s.0.borrow_mut().input = vec![b"cdef".to_vec(), b"ab".to_vec()];
    let mut m = *b"......";
    assert_eq!(w.readv(0, &mut m, vec![(0, 0), (0, 2), (2, 4)]), Ok(2));
    assert_eq!(&m, b"ab....");
    assert_eq!(s.0.borrow().input.len(), 1);
    assert_eq!(w.readv(0, &mut m, vec![(2, 1), (3, 2)]), Ok(3));
    assert_eq!(w.readv(0, &mut m, vec![(5, 1), (0, 1)]), Ok(1));
    assert_eq!(&m, b"abcdef");
    assert_eq!(w.readv(0, &mut m, vec![(0, 1)]), Err(EIO));

    s.0.borrow_mut().output_limit = Some(2);
    assert_eq!(w.writev(1, &mut m, vec![(0, 2), (2, 1)]), Ok(2));
    assert_eq!(w.writev(2, &mut m, vec![(2, 1)]), Err(EIO));
    s.0.borrow_mut().output_limit = Some(4);
    assert_eq!(w.writev(2, &mut m, vec![(2, 3), (5, 1)]), Ok(2));
    assert_eq!(s.0.borrow().out, b"abcd");
}

#[test]
fn every_recorded_call_is_linked() {
    // `HI` imports two of them; the rest are defined whether or not a module imports them.
    assert_eq!(CALLS.len(), 27);
    let mut sorted = CALLS.to_vec();
    sorted.sort();
    sorted.dedup();
    assert_eq!(sorted.len(), 27);
}

#[test]
fn resolves_paths() {
    assert_eq!(join(b"/a", b"b/../c/./d").unwrap(), b"/a/c/d");
    assert_eq!(join(b"/", b".").unwrap(), b"/");
    assert_eq!(join(b"/a", b"../..").unwrap_err(), ENOTCAPABLE);
    assert_eq!(join(b"/", b"/etc").unwrap_err(), ENOTCAPABLE);
    let (_, w) = setup();
    assert!(matches!(w.at(b"/src/sdk/lib/a.rlib"), At::Sdk(p) if p == b"lib/a.rlib"));
    assert!(matches!(w.at(b"/src/app/m.rs"), At::Proj(p) if p == b"p/m.rs"));
    assert!(matches!(w.at(b"/src/app/x/m.rs"), At::Nothing));
    assert!(matches!(w.at(b"/src"), At::Virt));
    assert!(matches!(w.at(b"/tmp/x"), At::Mem));
    assert!(
        Wasi::new(
            Box::new(Shared::default()),
            vec![(b"/".to_vec(), Src::Sdk(Vec::new()))]
        )
        .is_err()
    );
}

#[test]
fn reads_the_sdk_and_refuses_to_change_it() {
    let (_, mut w) = setup();
    w.fds = vec![None, None, None, None];
    let fd = w.open(b"/src/sdk/lib/a.rlib".to_vec(), 0, 0, 0).unwrap() as i32;
    let mut b = [0u8; 8];
    assert_eq!(w.read(fd, &mut b, true), Ok(5));
    assert_eq!(&b[..5], b"hello");
    assert_eq!(w.write(fd, b"x"), Err(EBADF));
    assert_eq!(w.open(b"/src/sdk/top".to_vec(), O_TRUNC, 0, 0), Err(EROFS));
    assert_eq!(w.open(b"/src/sdk/new".to_vec(), O_CREAT, 0, 0), Err(EROFS));
    assert_eq!(w.unlink(b"/src/sdk/top".to_vec()), Err(EROFS));
    assert_eq!(w.mkdir(b"/src/sdk/d".to_vec()), Err(EROFS));
    assert!(matches!(w.stat(b"/src/sdk/lib"), Ok(Kind::Dir)));
    assert_eq!(w.stat(b"/src/sdk/none").err(), Some(ENOENT));
    let names: Vec<_> = w.entries(b"/src/sdk").unwrap();
    assert_eq!(names, vec![(b"lib".to_vec(), DIR), (b"top".to_vec(), FILE)]);
    assert_eq!(
        w.entries(b"/src").unwrap(),
        vec![(b"app".to_vec(), DIR), (b"sdk".to_vec(), DIR)]
    );
}

#[test]
fn keeps_temporary_files_in_memory_and_writes_projects_at_close() {
    let (s, mut w) = setup();
    w.fds = vec![None, None, None, None];
    w.mkdir(b"/tmp/rustcX".to_vec()).unwrap();
    let fd = w
        .open(b"/tmp/rustcX/a.o".to_vec(), O_CREAT, RIGHT_FD_WRITE, 0)
        .unwrap() as i32;
    assert_eq!(w.write(fd, b"obj"), Ok(3));
    w.close(fd).unwrap();
    assert_eq!(w.rmdir(b"/tmp/rustcX".to_vec()), Err(ENOTEMPTY));
    w.rename(b"/tmp/rustcX/a.o".to_vec(), b"/tmp/x.a".to_vec())
        .unwrap();
    w.rmdir(b"/tmp/rustcX".to_vec()).unwrap();
    assert!(matches!(w.stat(b"/tmp/x.a"), Ok(Kind::File(3))));
    assert_eq!(
        w.rename(b"/tmp/x.a".to_vec(), b"/src/app/x.a".to_vec()),
        Err(EXDEV)
    );
    // Renames inside memory keep the tree whole.
    w.mkdir(b"/tmp/d".to_vec()).unwrap();
    w.mkdir(b"/tmp/d/e".to_vec()).unwrap();
    assert_eq!(
        w.rename(b"/tmp/d".to_vec(), b"/tmp/d/e/f".to_vec()),
        Err(EINVAL)
    );
    assert_eq!(
        w.rename(b"/tmp/x.a".to_vec(), b"/tmp/d".to_vec()),
        Err(EISDIR)
    );
    assert_eq!(
        w.rename(b"/tmp/d".to_vec(), b"/tmp/x.a".to_vec()),
        Err(ENOTDIR)
    );
    w.mkdir(b"/tmp/g".to_vec()).unwrap();
    assert_eq!(
        w.rename(b"/tmp/g".to_vec(), b"/tmp/d".to_vec()),
        Err(ENOTEMPTY)
    );
    w.rename(b"/tmp/d".to_vec(), b"/tmp/g".to_vec()).unwrap();
    assert!(matches!(w.stat(b"/tmp/g/e"), Ok(Kind::Dir)));
    assert_eq!(w.rename(b"/tmp/g".to_vec(), b"/".to_vec()), Err(EINVAL));
    // A project file: nothing reaches the project before the close.
    let fd = w
        .open(
            b"/src/app/Out.ELF".to_vec(),
            O_CREAT | O_TRUNC,
            RIGHT_FD_WRITE,
            0,
        )
        .unwrap() as i32;
    assert_eq!(w.write(fd, b"elf"), Ok(3));
    assert!(!s.0.borrow().files.contains_key(&b"p/Out.ELF"[..]));
    w.close(fd).unwrap();
    assert_eq!(s.0.borrow().files[&b"p/Out.ELF"[..]], b"elf");
    assert_eq!(w.mkdir(b"/src/app/d".to_vec()), Err(EPERM));
    assert_eq!(w.open(b"/src/app/none".to_vec(), 0, 0, 0), Err(ENOENT));
    // Only the project's files and nothing of /tmp went to the fake.
    let keys: Vec<_> = s.0.borrow().files.keys().cloned().collect();
    assert_eq!(
        keys,
        vec![
            b"p/Out.ELF".to_vec(),
            b"p/hi.wasm".to_vec(),
            b"p/m.rs".to_vec()
        ]
    );
}

#[test]
fn names_a_refusal_outside_the_workspace() {
    let (s, mut w) = setup();
    w.fds = vec![None, None, None, None];
    assert_eq!(w.open(b"/o/x.rs".to_vec(), 0, 0, 0), Err(EACCES));
    assert_eq!(
        s.0.borrow().notes,
        vec![b"wasirt: other/x.rs: E_RIGHTS".to_vec()]
    );
}

#[test]
fn parses_a_manifest() {
    let m = manifest(b"TempleOS SDK 1\n# a pin\nab 12 a/b\n").unwrap();
    assert_eq!(m.get(&b"a/b"[..]), Some(&12));
    assert_eq!(manifest(b"TempleOS SDK 2\n"), Err(1));
    assert_eq!(manifest(b"TempleOS SDK 1\nab x a\n"), Err(2));
    assert_eq!(manifest(b"TempleOS SDK 1\nab 1 /a\n"), Err(2));
}
