//! `fd_readdir`'s conversion of a directory to WASI's `dirent` records (#325 T7 finding 4, #454),
//! through a hand-assembled module that lists the preopened `/` and writes what it got.
use std::cell::RefCell;
use std::rc::Rc;
use wasirt::{E_IO, Src, Sys, Wasi};

/// Standard output only; nothing else is reached by listing `/`.
struct Out(Rc<RefCell<Vec<u8>>>);

impl Sys for Out {
    fn read(&mut self, _: &[u8]) -> Result<Vec<u8>, i64> {
        Err(E_IO)
    }
    fn create(&mut self, _: &[u8]) -> Result<u64, i64> {
        Err(E_IO)
    }
    fn commit(&mut self, _: u64, _: &[u8]) -> Result<(), i64> {
        Err(E_IO)
    }
    fn remove(&mut self, _: &[u8]) -> Result<(), i64> {
        Err(E_IO)
    }
    fn rename(&mut self, _: &[u8], _: &[u8]) -> Result<(), i64> {
        Err(E_IO)
    }
    fn list(&mut self, _: &[u8]) -> Result<Vec<Vec<u8>>, i64> {
        Err(E_IO)
    }
    fn sdk_open(&mut self, _: &[u8]) -> Result<u64, i64> {
        Err(E_IO)
    }
    fn sdk_read(&mut self, _: u64, _: u64, _: &mut [u8]) -> Result<usize, i64> {
        Err(E_IO)
    }
    fn close(&mut self, _: u64) {}
    fn output(&mut self, _: u32, bytes: &[u8]) {
        self.0.borrow_mut().extend_from_slice(bytes);
    }
    fn now(&mut self, _: bool) -> u64 {
        0
    }
    fn note(&mut self, _: &[u8]) {}
}

fn uleb(mut v: u64, out: &mut Vec<u8>) {
    loop {
        let b = (v & 0x7f) as u8;
        v >>= 7;
        out.push(if v == 0 { b } else { b | 0x80 });
        if v == 0 {
            break;
        }
    }
}

fn sleb(mut v: i64, out: &mut Vec<u8>) {
    loop {
        let b = (v & 0x7f) as u8;
        v >>= 7;
        let done = (v == 0 && b & 0x40 == 0) || (v == -1 && b & 0x40 != 0);
        out.push(if done { b } else { b | 0x80 });
        if done {
            break;
        }
    }
}

fn section(m: &mut Vec<u8>, id: u8, body: &[u8]) {
    m.push(id);
    uleb(body.len() as u64, m);
    m.extend_from_slice(body);
}

fn import(out: &mut Vec<u8>, name: &str, ty: u8) {
    for s in ["wasi_snapshot_preview1", name] {
        uleb(s.len() as u64, out);
        out.extend_from_slice(s.as_bytes());
    }
    out.extend_from_slice(&[0x00, ty]);
}

/// `n = fd_readdir(3, 24, len, cookie, 16)`, its errno stored at 20; then `fd_write` of bytes 16
/// to 280: the size written, the errno and the buffer.
fn module(len: i32, cookie: i64) -> Vec<u8> {
    let mut m = b"\0asm\x01\0\0\0".to_vec();
    section(
        &mut m,
        1,
        &[
            0x03, 0x60, 0x00, 0x00, // () -> ()
            0x60, 0x05, 0x7F, 0x7F, 0x7F, 0x7E, 0x7F, 0x01, 0x7F, // fd_readdir
            0x60, 0x04, 0x7F, 0x7F, 0x7F, 0x7F, 0x01, 0x7F, // fd_write
        ],
    );
    let mut imports = vec![0x02];
    import(&mut imports, "fd_readdir", 1);
    import(&mut imports, "fd_write", 2);
    section(&mut m, 2, &imports);
    section(&mut m, 3, &[0x01, 0x00]);
    section(&mut m, 5, &[0x01, 0x00, 0x01]);
    section(
        &mut m,
        7,
        &[
            0x02, 0x06, b'_', b's', b't', b'a', b'r', b't', 0x00, 0x02, 0x06, b'm', b'e', b'm',
            b'o', b'r', b'y', 0x02, 0x00,
        ],
    );
    let mut code = vec![0x00, 0x41, 20, 0x41, 3, 0x41, 24, 0x41];
    sleb(len.into(), &mut code);
    code.push(0x42);
    sleb(cookie, &mut code);
    code.extend_from_slice(&[0x41, 16, 0x10, 0x00, 0x36, 0x02, 0x00]); // call; i32.store
    code.extend_from_slice(&[0x41, 1, 0x41, 0, 0x41, 1, 0x41, 8, 0x10, 0x01, 0x1A, 0x0B]);
    let mut body = Vec::new();
    uleb(code.len() as u64, &mut body);
    body.extend_from_slice(&code);
    section(&mut m, 10, &[&[0x01][..], &body].concat());
    // The iovec at 0: 264 bytes at 16.
    section(
        &mut m,
        11,
        &[
            0x01, 0x00, 0x41, 0x00, 0x0B, 0x08, 16, 0, 0, 0, 0x08, 0x01, 0, 0,
        ],
    );
    m
}

type Entry = (u64, u32, u8, Vec<u8>);

/// The errno, and the records `fd_readdir` wrote: (next cookie, name length, type, name bytes
/// present), the last one possibly cut.
fn list(len: i32, cookie: i64) -> (u32, usize, Vec<Entry>) {
    let out = Rc::new(RefCell::new(Vec::new()));
    let mounts = vec![
        (b"/a".to_vec(), Src::Project(b"a".to_vec())),
        (b"/bb".to_vec(), Src::Project(b"b".to_vec())),
    ];
    let w = Wasi::new(Box::new(Out(out.clone())), mounts).unwrap();
    let (_, r) = w.run(module(len, cookie), vec![b"ls".to_vec()], Vec::new());
    assert_eq!(r, Ok(0));
    let o = out.borrow();
    assert_eq!(o.len(), 264);
    let u32_at = |i: usize| u32::from_le_bytes(o[i..i + 4].try_into().unwrap());
    let (n, errno) = (u32_at(0) as usize, u32_at(4));
    let buf = &o[8..8 + n];
    assert!(
        o[8 + n..].iter().all(|&b| b == 0),
        "nothing past the size written"
    );
    let mut es = Vec::new();
    let mut i = 0;
    while i < buf.len() {
        let d = &buf[i..buf.len().min(i + 24)];
        if d.len() < 24 {
            es.push((0, 0, 0, d.to_vec()));
            break;
        }
        let namlen = u32::from_le_bytes(d[16..20].try_into().unwrap());
        let name = &buf[i + 24..buf.len().min(i + 24 + namlen as usize)];
        es.push((
            u64::from_le_bytes(d[..8].try_into().unwrap()),
            namlen,
            d[20],
            name.to_vec(),
        ));
        i += 24 + namlen as usize;
    }
    (errno, n, es)
}

const DIR: u8 = 3;

#[test]
fn lists_the_root() {
    // `/` holds the two mounts and the memory tree's `/tmp`, in name order, cookies from 1.
    let (errno, n, es) = list(256, 0);
    assert_eq!((errno, n), (0, 25 + 26 + 27));
    let names: Vec<_> = es.iter().map(|e| (e.0, e.1, e.2, e.3.as_slice())).collect();
    assert_eq!(
        names,
        [
            (1, 1, DIR, &b"a"[..]),
            (2, 2, DIR, &b"bb"[..]),
            (3, 3, DIR, &b"tmp"[..])
        ]
    );
    // A size read as unsigned: -1 is 4 GiB, not an empty buffer.
    assert_eq!(list(-1, 0).1, n);
}

#[test]
fn fills_the_buffer_and_reads_on_from_a_cookie() {
    // A full buffer ends in a cut record; the caller reads on from the last whole one's cookie.
    let (errno, n, es) = list(30, 0);
    assert_eq!((errno, n), (0, 30));
    assert_eq!(es[0], (1, 1, DIR, b"a".to_vec()));
    assert_eq!(
        es[1].3.len(),
        5,
        "the second record is cut at the buffer's end"
    );
    let (_, n, es) = list(256, 1);
    assert_eq!(n, 26 + 27);
    assert_eq!((es[0].0, es[0].3.as_slice()), (2, &b"bb"[..]));
    // At or past the end, and a cookie that is negative as i64: nothing.
    assert_eq!(list(256, 3).1, 0);
    assert_eq!(list(256, -1).1, 0);
}
