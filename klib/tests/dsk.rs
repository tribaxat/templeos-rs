//! `klib::dsk` and `klib::compress` against the independent Python tools: images built by
//! `tools/scripts/mkimage.py` are read here, images written here are read back by
//! `tools/scripts/redsea_extract.py`, and the original ISO, when it lies in the
//! repository root, is read and its `.Z` files are expanded and compressed again.
use klib::compress::compress;
use klib::dsk::*;
use klib::hc::*;
use klib::mem::{blk_pool_init, free, heap_ctrl_init};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::ptr::null_mut;

type Tree = BTreeMap<String, Vec<u8>>;
const RECURSE_FILES: i64 = FUF_RECURSE | FUF_JUST_FILES;

/// A task with a heap, the block device globals and one RAM drive, `B`.
struct Machine {
    cx: Ctx,
    dv: *mut CDrv,
    disk: Vec<u8>,
    _ram: Vec<u64>,
}

fn zeroed<T>(n: usize) -> *mut T {
    vec![0u64; (n * size_of::<T>()).div_ceil(8)]
        .leak()
        .as_mut_ptr()
        .cast()
}

/// Mounts `disk` the way `BlkDevAdd` does (Kernel/BlkDev/DskAddDev.HC:29-50), with its
/// boot block at block `drv_offset`. The small structures are leaked.
fn machine(disk: Vec<u8>, drv_offset: i64) -> Result<Machine, Throw> {
    machine_with(disk, drv_offset, 8_000)
}

/// As `machine`, with a heap of `pags` pages of 512 bytes.
fn machine_with(mut disk: Vec<u8>, drv_offset: i64, pags: usize) -> Result<Machine, Throw> {
    let mut ram = vec![0u64; pags * 64];
    let (task, hc, blkdev) = (
        zeroed::<CTask>(1),
        zeroed::<CHeapCtrl>(1),
        zeroed::<CBlkDevGlbls>(1),
    );
    let cx = Ctx {
        fs: task,
        adam: task,
        blkdev,
        now: || 737_017 << 32,
        bounds: zeroed::<Bounds>(1),
        hw: None,
    };
    // SAFETY: every structure is zeroed, lives as long as the machine and is set up as
    // the module asks: slots for 26 devices and drives, a disk of `max_blk+1` blocks.
    unsafe {
        blk_pool_init(ram.as_mut_ptr().cast(), pags as i64);
        heap_ctrl_init(hc, task, ram.as_mut_ptr().cast());
        (*task).data_heap = hc;
        (*blkdev).blkdevs = zeroed(BLKDEVS_NUM as usize);
        (*blkdev).drvs = zeroed(DRVS_NUM as usize);
        for i in 0..DRVS_NUM as usize {
            (*blkdev).let_to_drv[i] = (*blkdev).drvs.add(i);
        }
        (*blkdev).boot_drv_let = b'B';
        (*blkdev).home_dir = c"B:/Home".as_ptr() as *mut u8;
        let bd = blk_dev_next_free_slot(&cx, b'B', BDT_RAM)?;
        (*bd).RAM_dsk = disk.as_mut_ptr();
        (*bd).max_blk = (disk.len() / 512) as i64 - 1;
        (*bd).drv_offset = drv_offset;
        (*bd).bd_signature = BD_SIGNATURE_VAL as u32;
        let dv = drv_make_free_slot(&cx, b'B')?;
        (*dv).bd = bd;
        (*dv).drv_offset = drv_offset;
        (*dv).size = (*bd).max_blk + 1 - drv_offset;
        (*dv).dv_signature = DRV_SIGNATURE_VAL as u32;
        (*dv).fs_type = FSt_REDSEA as u16;
        blk_dev_init(&cx, bd)?;
        drv(&cx, b'B')?;
        Ok(Machine {
            cx,
            dv,
            disk,
            _ram: ram,
        })
    }
}

#[test]
fn live_drive_is_bounded_and_separate_from_boot() {
    let small = machine(vec![0; 512 * 256], 0).unwrap();
    let m = machine_with(vec![0; 512 * 256], 0, 80_000).unwrap();
    let boot = m.disk.clone();
    // SAFETY: both machines own their heaps and tables. No hardware callback exists.
    unsafe {
        assert_eq!(live_drive(&small.cx), Err(Throw::OutMem));
        assert!(let2drv(&small.cx, b'C').is_err());
        live_drive(&m.cx).unwrap();
        let c = let2drv(&m.cx, b'C').unwrap();
        assert_eq!(red_sea_free(&m.cx, b'C').unwrap().2, 65536);
        assert!(blk_write(&m.cx, c, [0; 512].as_ptr(), 65536, 1).is_err());
        file_write(&m.cx, b"C:/Try.TXT", b"temporary", 0, 0).unwrap();
        assert_eq!(live_drive(&m.cx), Err(Throw::Drv));
    }
    assert_eq!(m.read("C:/Try.TXT").unwrap().unwrap(), b"temporary");
    assert_eq!(m.disk, boot);
}

impl Machine {
    fn read(&self, name: &str) -> Result<Option<Vec<u8>>, Throw> {
        let mut size = 0;
        // SAFETY: the machine is set up; a result holds `size` bytes and a zero.
        unsafe {
            let p = file_read(&self.cx, name.as_bytes(), Some(&mut size), None)?;
            if p.is_null() {
                return Ok(None);
            }
            let data = std::slice::from_raw_parts(p, size as usize + 1).to_vec();
            free(p);
            assert_eq!(data[size as usize], 0, "{name}");
            Ok(Some(data[..size as usize].to_vec()))
        }
    }

    /// The files under `mask` by `FilesFind`: name without the drive, entry.
    fn list(&self, mask: &str, flags: i64) -> Result<Vec<(String, CDirEntry)>, Throw> {
        let mut out = Vec::new();
        // SAFETY: the list's nodes are live until `dir_tree_del`.
        unsafe {
            let head = files_find(&self.cx, mask.as_bytes(), flags)?;
            let mut de = head;
            while !de.is_null() {
                let name = String::from_utf8_lossy(klib::cstr((*de).full_name)).into_owned();
                assert!((*de).sub.is_null());
                out.push((name[2..].to_string(), *de));
                de = (*de).next;
            }
            dir_tree_del(head);
        }
        Ok(out)
    }

    fn cur_dir(&self) -> String {
        // SAFETY: the task's directory is a string.
        unsafe { String::from_utf8_lossy(klib::cstr((*self.cx.fs).cur_dir)).into_owned() }
    }
}

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("..")
}

fn tmp(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("dsk")
        .join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn py(script: &str, args: &[&Path]) {
    let out = Command::new("py")
        .arg("-I")
        .arg(repo().join("tools/scripts").join(script))
        .args(args)
        .output()
        .expect("py runs");
    assert!(
        out.status.success(),
        "{script}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(!text.contains("FAILED"), "{script}: {text}");
}

/// The files of a host directory by their TempleOS path, and its directories.
fn host_tree(root: &Path) -> (Tree, Vec<String>) {
    fn walk(dir: &Path, at: &str, files: &mut Tree, dirs: &mut Vec<String>) {
        for e in std::fs::read_dir(dir).unwrap() {
            let p = e.unwrap().path();
            let name = format!("{at}/{}", p.file_name().unwrap().to_string_lossy());
            if p.is_dir() {
                walk(&p, &name, files, dirs);
                dirs.push(name);
            } else {
                files.insert(name, std::fs::read(&p).unwrap());
            }
        }
    }
    let (mut files, mut dirs) = (Tree::new(), Vec::new());
    walk(root, "", &mut files, &mut dirs);
    (files, dirs)
}

fn write_tree(root: &Path, files: &Tree) {
    for (name, data) in files {
        let p = root.join(&name[1..]);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, data).unwrap();
    }
}

fn noise(n: usize) -> Vec<u8> {
    (0..n)
        .map(|i| (i * i % 251) as u8 ^ (i >> 7) as u8)
        .collect()
}

fn small_tree() -> Tree {
    let mut files = Tree::from([
        ("/A.HC".into(), b"\"Hello\\n\";\n".to_vec()),
        ("/Empty.DD".into(), vec![]),
        ("/Big.BIN".into(), noise(70_000)),
        ("/Sub/B.HC".into(), vec![b'x'; 512]),
        ("/Sub/Deep/C.TXT".into(), b"deep".to_vec()),
        ("/Sub/Packed.DD.Z".into(), compress(&noise(3000))),
    ]);
    for i in 0..20 {
        files.insert(format!("/Many/F{i:02}.HC"), format!("{i}").into_bytes()); // a directory of three blocks
    }
    files
}

/// An image of `files` by `mkimage.py`, with `free` megabytes unused.
fn image(name: &str, files: &Tree, free: &str) -> Vec<u8> {
    let dir = tmp(name);
    write_tree(&dir.join("src"), files);
    let img = dir.join("img");
    py(
        "mkimage.py",
        &[Path::new("--free"), Path::new(free), &img, &dir.join("src")],
    );
    std::fs::read(img).unwrap()
}

/// What `redsea_extract.py` finds in the machine's disk.
fn extract(m: &Machine, name: &str) -> (Tree, Vec<String>) {
    let dir = tmp(name);
    std::fs::write(dir.join("img"), &m.disk).unwrap();
    py("redsea_extract.py", &[&dir.join("img"), &dir.join("out")]);
    host_tree(&dir.join("out"))
}

/// Every file is found by `FilesFind` and read by `FileRead` with the bytes of the tree;
/// a file stored under a `.Z` name is read expanded.
fn check_reads(m: &Machine, files: &Tree) {
    let mut found = m.list("/*", RECURSE_FILES).unwrap();
    found.sort_by(|a, b| a.0.cmp(&b.0));
    let names: Vec<&String> = found.iter().map(|(n, _)| n).collect();
    assert_eq!(names, files.keys().collect::<Vec<_>>());
    for ((name, de), data) in found.iter().zip(files.values()) {
        assert_eq!({ de.size }, data.len() as i64, "{name}");
        let want = if name.ends_with(".Z") {
            klib_expand(data)
        } else {
            data.clone()
        };
        assert!(m.read(name).unwrap() == Some(want), "{name}");
    }
}

/// `red_sea_free_run`, the modern file service's check before a write (AD7): a file of the
/// whole run fits, one block more does not, and the failed write changes nothing. The free
/// blocks GUI26's totals report shrink by exactly the file's blocks.
#[test]
fn free_run_bounds_a_write() {
    let m = machine(image("freerun", &small_tree(), "1"), 0).unwrap();
    // SAFETY: the machine is set up.
    let run = unsafe { red_sea_free_run(&m.cx, b'B') }.unwrap() as usize;
    assert!(run > 0);
    // SAFETY: as above.
    let (best, free, size) = unsafe { red_sea_free(&m.cx, b'B') }.unwrap();
    assert!(best == run as i64 && free >= best && size > free);
    let (over, fits) = (
        vec![1; (run + 1) * BLK_SIZE as usize],
        vec![2; run * BLK_SIZE as usize],
    );
    // SAFETY: the machine is set up.
    unsafe {
        assert!(file_write(&m.cx, b"/Sub/Over.BIN", &over, 0, 0).is_err());
        assert_eq!(red_sea_free_run(&m.cx, b'B'), Ok(run as i64));
        assert!(file_write(&m.cx, b"/Sub/Fits.BIN", &fits, 0, 0).unwrap() > 0);
        assert!(red_sea_free_run(&m.cx, b'B').unwrap() < run as i64);
        assert_eq!(
            red_sea_free(&m.cx, b'B').map(|f| (f.1, f.2)),
            Ok((free - run as i64, size))
        );
    }
    assert_eq!(m.read("/Sub/Over.BIN").unwrap(), None);
    assert_eq!(m.read("/Sub/Fits.BIN").unwrap(), Some(fits));
}

/// `red_sea_free` saturates the free total: a corrupt bitmap may give a free-list node any
/// size, and two nodes of `i64::MAX` would overflow a plain sum.
#[test]
fn free_total_saturates() {
    let m = machine(image("freesat", &small_tree(), "1"), 0).unwrap();
    // SAFETY: the machine is set up; the extra node lives on the stack until it is unlinked
    // again, and the first node's size is restored.
    unsafe {
        let before = red_sea_free(&m.cx, b'B').unwrap();
        let head = (&raw mut (*m.dv).next_free).cast::<CFreeLst>();
        let first = (*m.dv).next_free;
        assert!(first != head);
        let old = (*first).size;
        let mut extra = CFreeLst {
            next: first,
            last: head,
            start: 0,
            size: i64::MAX,
        };
        (*first).last = &raw mut extra;
        (*m.dv).next_free = &raw mut extra;
        (*first).size = i64::MAX;
        let huge = red_sea_free(&m.cx, b'B');
        // Restored before any assertion, so a failure does not leave the drive on the stack.
        (*m.dv).next_free = first;
        (*first).last = head;
        (*first).size = old;
        assert_eq!(huge, Ok((i64::MAX, i64::MAX, before.2)));
        assert_eq!(red_sea_free(&m.cx, b'B'), Ok(before));
    }
}

/// `rename`, the modern file service's rename (AD10): in place, a directory with its
/// entries, refused for a missing entry, a taken, dot or invalid name; names with spaces
/// pass; the extractor reads the result.
#[test]
fn renames_in_place() {
    let mut files = small_tree();
    let m = machine(image("rename", &files, "1"), 0).unwrap();
    let cx = &m.cx;
    // SAFETY: the machine is set up.
    unsafe {
        assert_eq!(rename(cx, b"/A.HC", b"with space.HC"), Ok(true));
        assert_eq!(rename(cx, b"/Sub", b"Moved"), Ok(true));
        assert_eq!(rename(cx, b"/Moved/Deep/C.TXT", b"D.TXT"), Ok(true));
        assert_eq!(rename(cx, b"/Missing", b"X"), Ok(false));
        assert_eq!(rename(cx, b"/Empty.DD", b"Big.BIN"), Ok(false));
        assert_eq!(rename(cx, b"/Empty.DD", b".."), Ok(false));
        assert_eq!(rename(cx, b"/Empty.DD", b"a*b"), Ok(false));
        assert_eq!(rename(cx, b"/Empty.DD", &[b'a'; 38]), Ok(false));
        assert_eq!(rename(cx, b"/Many/..", b"X"), Ok(false));
    }
    let moved: Tree = files
        .iter()
        .map(|(n, d)| {
            let n = n
                .replacen("/A.HC", "/with space.HC", 1)
                .replacen("/Sub/", "/Moved/", 1)
                .replacen("/Deep/C.TXT", "/Deep/D.TXT", 1);
            (n, d.clone())
        })
        .collect();
    files = moved;
    for (name, data) in &files {
        if !name.ends_with(".Z") {
            assert_eq!(m.read(name).unwrap().as_ref(), Some(data), "{name}");
        }
    }
    // The extractor expands the `.Z` file under its name without `.Z`.
    let (mut got, _) = extract(&m, "rename");
    assert!(got.remove("/Moved/Packed.DD").is_some());
    files.remove("/Moved/Packed.DD.Z");
    assert!(got == files);
}

/// `file_read_exact`, the modern file service's read (AD7): the name itself only, never its
/// `.Z` twin or a file of that name in a directory above.
#[test]
fn exact_read_stays_in_its_directory() {
    let files = small_tree();
    let m = machine(image("exact", &files, "1"), 0).unwrap();
    let exact = |name: &str| -> Result<Option<(Vec<u8>, i64)>, Throw> {
        // SAFETY: the machine is set up; a result holds `size` bytes.
        unsafe {
            let (p, size, attr) = file_read_exact(&m.cx, name.as_bytes(), i64::MAX)?;
            if p.is_null() {
                return Ok(None);
            }
            let data = std::slice::from_raw_parts(p, size as usize).to_vec();
            free(p);
            Ok(Some((data, attr)))
        }
    };
    assert_eq!(exact("/Sub/Deep/C.TXT").unwrap().unwrap().0, b"deep");
    assert_eq!(exact("/Empty.DD").unwrap().unwrap().0, b"");
    // `file_read` finds these through the directories above or the other form of the name.
    assert_eq!(
        m.read("/Sub/Deep/A.HC").unwrap().as_ref(),
        files.get("/A.HC")
    );
    assert_eq!(exact("/Sub/Deep/A.HC").unwrap(), None);
    assert_eq!(exact("/A.HC.Z").unwrap(), None);
    assert_eq!(exact("/Sub/Packed.DD").unwrap(), None);
    // A `.Z` file is returned as stored, its attribute set; the service refuses its name.
    let (raw, attr) = exact("/Sub/Packed.DD.Z").unwrap().unwrap();
    assert_eq!(
        (raw.as_slice(), attr & RS_ATTR_COMPRESSED != 0),
        (&files["/Sub/Packed.DD.Z"][..], true)
    );
    assert_eq!(exact("/NoDir/A.HC").map(|r| r.is_none()), Ok(true));
    // Over the bound: null with the size from the directory entry, and nothing allocated.
    let before = unsafe { (*(*m.cx.fs).data_heap).used_u8s }; // SAFETY: the task's heap
    // SAFETY: the machine is set up.
    let (p, size, _) = unsafe { file_read_exact(&m.cx, b"/Big.BIN", 69_999) }.unwrap();
    assert_eq!((p.is_null(), size), (true, 70_000));
    assert_eq!(unsafe { (*(*m.cx.fs).data_heap).used_u8s }, before); // SAFETY: as above
    // SAFETY: the machine is set up; the result holds 70,000 bytes.
    let (p, size, _) = unsafe { file_read_exact(&m.cx, b"/Big.BIN", 70_000) }.unwrap();
    assert_eq!((p.is_null(), size), (false, 70_000));
    unsafe { free(p) }; // SAFETY: allocated above
    assert_eq!(m.cur_dir(), "/");
    // The service's pattern, a whole-file write then an exact read, leaves nothing allocated
    // once the directory exists.
    let used = || unsafe { (*(*m.cx.fs).data_heap).used_u8s }; // SAFETY: the task's heap
    let mut after_first = 0;
    for i in 0..100u32 {
        let data = i.to_le_bytes().repeat(300);
        // SAFETY: the machine is set up.
        let first = unsafe { file_write(&m.cx, b"/Svc/F.BIN", &data, 0, 0) }.unwrap();
        assert!(first > 0);
        assert_eq!(exact("/Svc/F.BIN").unwrap().unwrap().0, data);
        if i == 0 {
            after_first = used();
        }
    }
    assert_eq!(used(), after_first);
}

/// `file_read_at` (X1): any range of a file, at any offset, read from its run of blocks
/// without the rest of the file and without a heap allocation; found as `file_read_exact`
/// finds it; a range past the end reads nothing; a replaced file shows another run.
#[test]
fn read_at_reads_any_range() {
    let files = small_tree();
    let m = machine(image("read_at", &files, "1"), 0).unwrap();
    let big = &files["/Big.BIN"];
    let used = || unsafe { (*(*m.cx.fs).data_heap).used_u8s }; // SAFETY: the task's heap
    let at = |name: &str, off: u64, n: usize| {
        let mut buf = vec![0xEEu8; n];
        // SAFETY: the machine is set up.
        let run = unsafe { file_read_at(&m.cx, name.as_bytes(), off, &mut buf) }.unwrap();
        (run, buf)
    };
    let (run, _) = at("/Big.BIN", 0, 0);
    let run = run.unwrap();
    assert_eq!(run.size, 70_000);
    let before = used();
    for (off, n) in [
        (0, 512),
        (1, 511),
        (100, 1500),
        (511, 2),
        (512, 4096),
        (69_000, 1000),
        (0, 70_000),
    ] {
        let (r, buf) = at("/Big.BIN", off as u64, n);
        assert_eq!((r, &buf[..]), (Some(run), &big[off..off + n]), "{off} {n}");
    }
    assert_eq!(used(), before);
    // `run_read`: the same bytes from the run alone, nothing past its size.
    let mut buf = vec![0u8; 3000];
    // SAFETY: the machine is set up.
    unsafe { run_read(&m.cx, b'B', run, 1234, &mut buf) }.unwrap();
    assert_eq!(&buf[..], &big[1234..4234]);
    // SAFETY: as above.
    assert!(unsafe { run_read(&m.cx, b'B', run, 69_000, &mut buf) }.is_err());
    // Past the end, even by one byte: the run, nothing read.
    for (off, n) in [(69_999, 2), (70_000, 1), (u64::MAX, 1)] {
        let (r, buf) = at("/Big.BIN", off, n);
        assert_eq!(
            (r, buf.iter().all(|&b| b == 0xEE)),
            (Some(run), true),
            "{off}"
        );
    }
    assert_eq!(at("/Big.BIN", 70_000, 0).0, Some(run));
    // Exactly that name, a file: no `.Z` twin, no directory above, no directory.
    assert_eq!(at("/Sub/Deep/A.HC", 0, 1).0, None);
    assert_eq!(at("/Sub/Packed.DD", 0, 1).0, None);
    assert_eq!(at("/Sub", 0, 0).0, None);
    let (r, buf) = at("/Sub/Packed.DD.Z", 0, 4);
    assert_eq!(
        (r.is_some(), &buf[..]),
        (true, &files["/Sub/Packed.DD.Z"][..4])
    );
    // SAFETY: the machine is set up.
    assert!(unsafe { file_write(&m.cx, b"/Big.BIN", b"new", 0, 0) }.unwrap() > 0);
    let (r, buf) = at("/Big.BIN", 0, 3);
    assert!(r.is_some_and(|r| r != run && r.size == 3));
    assert_eq!(buf, b"new");
}

#[test]
fn reads_a_small_image() {
    let files = small_tree();
    let m = machine(image("small", &files, "1"), 0).unwrap();
    check_reads(&m, &files);
    // The other form of a name, and the directories above (Kernel/BlkDev/DskFile.HC:18-60).
    assert_eq!(m.read("/Sub/Packed.DD").unwrap(), Some(noise(3000)));
    assert_eq!(m.read("/Sub/Packed.DD.Z").unwrap(), Some(noise(3000)));
    assert_eq!(m.read("/A.HC.Z").unwrap().as_ref(), files.get("/A.HC"));
    assert_eq!(
        m.read("/Sub/Deep/A.HC").unwrap().as_ref(),
        files.get("/A.HC")
    );
    assert_eq!(m.read("/Sub/Deep/Missing.HC").unwrap(), None);
    assert_eq!(m.read("/NoDir/A.HC").unwrap(), None);
    // Nothing stays allocated: the heap of 4 MB would run out.
    for _ in 0..3000 {
        assert_eq!(m.read("/Sub/Deep/Packed.DD").unwrap(), Some(noise(3000)));
        assert_eq!(m.read("/Sub/Deep/Missing.HC").unwrap(), None);
        assert_eq!(m.list("/*", RECURSE_FILES).unwrap().len(), files.len());
    }
    assert_eq!(m.cur_dir(), "/");
    let names = |mask: &str, flags| -> Vec<String> {
        m.list(mask, flags)
            .unwrap()
            .into_iter()
            .map(|(n, _)| n)
            .collect()
    };
    // Directories first, then by extension, then by name (Kernel/BlkDev/DskDirA.HC:59).
    assert_eq!(
        names("/*", 0),
        [
            "/.",
            "/..",
            "/Many",
            "/Sub",
            "/Big.BIN",
            "/Empty.DD",
            "/A.HC"
        ]
    );
    assert_eq!(
        names("/Sub/*.HC;*.TXT", FUF_RECURSE | FUF_FLATTEN_TREE),
        ["/Sub/Deep", "/Sub/Deep/C.TXT", "/Sub/B.HC"]
    );
    let mut text = names("/*", RECURSE_FILES | FUF_JUST_TXT);
    text.sort();
    assert_eq!(
        text,
        files
            .keys()
            .filter(|n| !n.ends_with(".BIN"))
            .cloned()
            .collect::<Vec<_>>()
    );
    // SAFETY: the machine is set up; results are freed or checked for null.
    unsafe {
        let cx = &m.cx;
        assert_eq!(cd(cx, Some(b"/Sub/Deep"), false), Ok(true));
        assert_eq!(m.cur_dir(), "/Sub/Deep");
        assert_eq!(cd(cx, Some(b"../../Many/Nope"), false), Ok(false));
        assert_eq!(m.cur_dir(), "/Many");
        assert_eq!(is_dir(cx, b"B:/Sub/Deep"), Ok(true));
        assert_eq!(is_dir(cx, b"/Sub/B.HC"), Ok(false));
        assert_eq!(m.cur_dir(), "/Many");
        let mut de: CDirEntry = std::mem::zeroed();
        assert_eq!(
            file_find(cx, b"F07.HC.Z", &mut de, FUF_Z_OR_NOT_Z),
            Ok(true)
        );
        assert_eq!(klib::cstr(de.full_name), b"B:/Many/F07.HC");
        free(de.full_name);
        assert_eq!(
            file_find(cx, b"A.HC", &mut de, FUF_SCAN_PARENTS | FUF_JUST_FILES),
            Ok(true)
        );
        assert_eq!(klib::cstr(de.full_name), b"B:/A.HC");
        free(de.full_name);
        assert_eq!(file_find(cx, b"A.HC", null_mut(), 0), Ok(false));
        assert_eq!(
            file_find(cx, b"/Sub", null_mut(), FUF_JUST_FILES),
            Ok(false)
        );
        assert_eq!(file_find(cx, b"Q:/A.HC", null_mut(), 0), Ok(false));
        assert_eq!(
            file_find(cx, b"A.HC", null_mut(), FUF_RECURSE),
            Err(Throw::Fuf)
        );
        for (name, flags, want) in [
            ("../A.HC", 0, "B:/A.HC"),
            ("~/X", 0, "B:/Home/X"),
            ("::/Sub/./Deep/../B.HC", 0, "B:/Sub/B.HC"),
            ("/A.HC.Z", FUF_Z_OR_NOT_Z, "B:/A.HC"),
        ] {
            let abs = file_name_abs(cx, name.as_bytes(), flags).unwrap();
            assert_eq!(klib::cstr(abs), want.as_bytes(), "{name}");
            free(abs);
        }
        // Upwards from the directory of the name, but never in the root (DskStrA.HC:311).
        for (name, want) in [("B", "B:/Sub/B.HC"), ("A", "B:/Sub/Deep/A.HC")] {
            let st = dir_file(cx, b"/Sub/Deep/C.TXT", Some(name.as_bytes()), b"HC").unwrap();
            assert_eq!(klib::cstr(st), want.as_bytes());
            free(st);
        }
    }
}

#[test]
fn reads_the_whole_tree() {
    let root = repo().join("extracted/TempleOS");
    if !root.exists() {
        eprintln!(
            "skipped: {} is missing; run tools/scripts/redsea_extract.py",
            root.display()
        );
        return;
    }
    let dir = tmp("full");
    py("mkimage.py", &[&dir.join("img"), &root]);
    let (files, _) = host_tree(&root);
    let disk = std::fs::read(dir.join("img")).unwrap();
    assert!(disk.len() > files.values().map(Vec::len).sum::<usize>() + (16 << 20));
    let m = machine_with(disk, 0, 150_000).unwrap();
    check_reads(&m, &files);
    // SAFETY: the machine is set up.
    unsafe { assert!(file_write(&m.cx, b"/Home/Big.BIN", &noise(15 << 20), 0, 0).unwrap() > 0) };
    assert_eq!(m.read("/Home/Big.BIN").unwrap(), Some(noise(15 << 20)));
}

/// Writes, a directory, a copy and deletions, then the image as `redsea_extract.py` sees it.
fn write_and_extract(m: &Machine, files: Tree, name: &str) {
    let big = noise(40_000);
    // The extractor writes a `.Z` file expanded under the name without `.Z`.
    let mut files: Tree = files
        .into_iter()
        .map(|(n, d)| {
            if n.ends_with(".Z") {
                (n[..n.len() - 2].to_string(), klib_expand(&d))
            } else {
                (n, d)
            }
        })
        .collect();
    // SAFETY: the machine is set up.
    unsafe {
        let cx = &m.cx;
        let mut put = |name: &str, data: &[u8]| {
            assert!(
                matches!(file_write(cx, name.as_bytes(), data, 0, 0), Ok(c) if c != 0),
                "{name}"
            );
            files.insert(name.trim_end_matches(".Z").into(), data.to_vec());
        };
        put("/New.TXT", b"new");
        put("/Zip.DD.Z", &big);
        put("/Made/By/Write/X.BIN", &big[..513]);
        put("/None.DD", b"");
        put("/Twice.DD", &big);
        put("/Twice.DD", b"shorter");
        for i in 0..40 {
            put(&format!("/Made/G{i:02}.HC"), &big[..i * 100]); // the directory moves as it grows
        }
        assert_eq!(dir_mk(cx, b"/Made/Dir", 0), Ok(true));
        assert_eq!(dir_mk(cx, b"/Made/Dir", 0), Ok(false));
        assert_eq!(dir_mk(cx, b"/Made/Bad*Name", 0), Ok(false));
        put("/Made/Dir/In.TXT", b"inside");
        assert_eq!(
            copy_single(cx, b"/Twice.DD", b"/Made/Dir/Copy.DD"),
            Ok(true)
        );
        assert_eq!(
            copy_single(cx, b"/Zip.DD.Z", b"/Made/Unzipped.DD"),
            Ok(true)
        );
        assert_eq!(
            copy_single(cx, b"/Made/G33.HC", b"/Made/G33.HC.Z"),
            Ok(true)
        );
        assert_eq!(
            copy_single(cx, b"/Made/G33.HC", b"/Made/Dir/../G33.HC"),
            Ok(false)
        );
        assert_eq!(copy_single(cx, b"/Missing", b"/Made/Dir/M"), Ok(false));
        assert_eq!(del(cx, b"/Made/G1*.HC;!*5*", false, false), Ok(9));
        assert_eq!(del(cx, b"/New.TXT", false, false), Ok(1));
        assert_eq!(del(cx, b"/New.TXT", false, false), Ok(0));
        // Blocks that were freed are used again: the drive does not fill up.
        for _ in 0..300 {
            put("/Made/Again.BIN", &big);
        }
        files.insert("/Made/Dir/Copy.DD".into(), b"shorter".to_vec());
        files.insert("/Made/Unzipped.DD".into(), big.clone());
        files.retain(|n, _| n != "/New.TXT" && !(n.starts_with("/Made/G1") && n != "/Made/G15.HC"));
        let f = fopen(cx, b"/Made/Open.BIN", b"w", 3).unwrap();
        assert_eq!(fblk_write(cx, f, big.as_ptr(), FFB_NEXT_BLK, 2), Ok(true));
        assert_eq!(
            fblk_write(cx, f, big[1024..].as_ptr(), FFB_NEXT_BLK, 2),
            Ok(false)
        );
        assert_eq!(fblk_write(cx, f, big[1024..].as_ptr(), 2, 1), Ok(true));
        fclose(cx, f).unwrap();
        files.insert("/Made/Open.BIN".into(), big[..1536].to_vec());
        let f = fopen(cx, b"/Made/Open.BIN", b"r", 0).unwrap();
        let mut blk = [0u8; 512];
        assert_eq!(fblk_read(cx, f, blk.as_mut_ptr(), 1, 1), Ok(true));
        assert_eq!(blk, big[512..1024]);
        assert_eq!(fblk_read(cx, f, blk.as_mut_ptr(), 3, 1), Ok(false));
        assert_eq!(fblk_write(cx, f, blk.as_ptr(), 0, 1), Ok(false));
        fclose(cx, f).unwrap();
        assert!(fopen(cx, b"/Made/Missing.BIN", b"r", 0).unwrap().is_null());
    }
    for (name, data) in &files {
        assert_eq!(m.read(name).unwrap().as_ref(), Some(data), "{name}");
    }
    let (got, dirs) = extract(m, name);
    assert_eq!(
        got.keys().collect::<Vec<_>>(),
        files.keys().collect::<Vec<_>>()
    );
    assert!(got == files);
    assert!(
        dirs.contains(&"/Made/Dir".to_string()) && dirs.contains(&"/Made/By/Write".to_string())
    );
}

/// A stored `.Z` file as `redsea_extract.py` writes it.
fn klib_expand(arc: &[u8]) -> Vec<u8> {
    let (_ram, hc) = heap();
    // SAFETY: the heap is live; the result holds the returned count of bytes.
    unsafe {
        let (p, n) = klib::compress::expand_buf(arc, hc).unwrap();
        std::slice::from_raw_parts(p, n as usize).to_vec()
    }
}

fn heap() -> (Vec<u64>, *mut CHeapCtrl) {
    let mut ram = vec![0u64; 20_000 * 64];
    let hc = zeroed::<CHeapCtrl>(1);
    // SAFETY: the pool memory lives as long as the caller keeps it.
    unsafe {
        blk_pool_init(ram.as_mut_ptr().cast(), 20_000);
        heap_ctrl_init(hc, null_mut(), ram.as_mut_ptr().cast());
    }
    (ram, hc)
}

#[test]
fn writes_what_the_extractor_reads() {
    let files = small_tree();
    let m = machine(image("write", &files, "1"), 0).unwrap();
    write_and_extract(&m, files, "written");
}

#[test]
fn formats_an_empty_disk() {
    // `BlkDevInit` formats a RAM disk without a boot block (Kernel/BlkDev/DskBlkDev.HC:47-50).
    let m = machine(vec![0; 2 << 20], 0).unwrap();
    assert_eq!(m.list("/*", 0).unwrap().len(), 2);
    write_and_extract(&m, Tree::new(), "formatted");
}

/// The original ISO: every file expands to what `redsea_extract.py` wrote, and
/// `CompressBuf` gives back the bytes that the original system stored.
#[test]
fn original_iso() {
    let (iso, root) = (
        repo().join("TempleOS_v5-03.ISO"),
        repo().join("extracted/TempleOS"),
    );
    if !iso.exists() || !root.exists() {
        eprintln!(
            "skipped: {} or {} is missing",
            iso.display(),
            root.display()
        );
        return;
    }
    let (files, _) = host_tree(&root);
    let m = machine_with(std::fs::read(iso).unwrap(), 88, 150_000).unwrap();
    let found = m.list("/*", RECURSE_FILES).unwrap();
    assert_eq!(found.len(), files.len());
    let mut packed = 0;
    for (name, de) in found {
        let data = m.read(&name).unwrap().unwrap();
        assert_eq!(
            Some(&data),
            files.get(name.trim_end_matches(".Z")),
            "{name}"
        );
        if name.ends_with(".Z") {
            let (dir, file) = name.rsplit_once('/').unwrap();
            let (mut size, mut attr) = (0, 0);
            // SAFETY: the machine is set up; the result holds `size` bytes.
            unsafe {
                let dir = if dir.is_empty() { "/" } else { dir };
                let raw = red_sea_file_read(
                    &m.cx,
                    m.dv,
                    dir.as_bytes(),
                    file.as_bytes(),
                    &mut size,
                    &mut attr,
                )
                .unwrap();
                assert!(
                    !raw.is_null() && size == de.size && attr & RS_ATTR_COMPRESSED != 0,
                    "{name}"
                );
                assert!(
                    compress(&data) == std::slice::from_raw_parts(raw, size as usize),
                    "{name}"
                );
                free(raw);
            }
            packed += 1;
        }
    }
    assert_eq!(packed, 644);
}

#[test]
fn bounded_listing_preserves_files_find_ties() {
    let mut disk = image("listing-ties", &small_tree(), "1");
    let root = i64::from_le_bytes(disk[24..32].try_into().unwrap());
    let start = root as usize * 512 + 128;
    // Write directly so a host filesystem cannot normalize the trailing dot.
    disk[start..start + 192].fill(0);
    disk[start + 2] = b'a';
    disk[start + 66..start + 68].copy_from_slice(b"a.");
    let m = machine(disk, 0).unwrap();
    let expected: Vec<_> = m
        .list("/*", 0)
        .unwrap()
        .into_iter()
        .filter(|(n, _)| n != "/." && n != "/..")
        .map(|(n, _)| n.as_bytes()[1..].to_vec())
        .collect();
    assert_eq!(expected.len(), 2);
    // SAFETY: the machine owns the mounted disk.
    let names = unsafe { red_sea_dir_names(&m.cx, m.dv, root, 2) }
        .unwrap()
        .unwrap();
    assert_eq!(names[1], expected);
}

#[test]
fn bounded_directory_stops_before_unreadable_tail() {
    const LIMIT: usize = 4096;
    let mut disk = image("bounded", &small_tree(), "1");
    // Advertise one more block than is readable. A whole-directory read fails.
    let bytes = (LIMIT / 8 + 1) * 512;
    let start = disk.len() - bytes;
    let child = &mut disk[start - 512..start];
    child.fill(0);
    child[48..56].copy_from_slice(&512i64.to_le_bytes());
    child[66..68].copy_from_slice(b"..");
    child[130] = b'y';
    let dir = &mut disk[start..];
    dir[66..68].copy_from_slice(b"..");
    dir[48..56].copy_from_slice(&((bytes + 512) as i64).to_le_bytes());
    dir[128..].fill(0);
    for (i, e) in dir.chunks_exact_mut(64).enumerate().skip(2) {
        e[2] = b'x';
        if i == 2 {
            e[..2].copy_from_slice(&(RS_ATTR_DELETED as u16).to_le_bytes());
        } else if i == 3 {
            e[..2].copy_from_slice(&(RS_ATTR_DIR as u16).to_le_bytes());
            e[40..48].copy_from_slice(&((start / 512 - 1) as i64).to_le_bytes());
        }
    }
    let next = start + (4 + LIMIT) * 64;
    disk[next + 2] = 0; // stop even with live entries after it
    let mut m = machine(disk, 0).unwrap();
    // SAFETY: the mounted RAM disk stays allocated, only entry bytes change between calls.
    unsafe {
        let root = (*m.dv).root_clus;
        let names = red_sea_dir_names(&m.cx, m.dv, root, LIMIT)
            .unwrap()
            .unwrap();
        let expected: Vec<_> = m
            .list("/*", 0)
            .unwrap()
            .into_iter()
            .filter(|(n, _)| n != "/." && n != "/..")
            .map(|(n, _)| n.as_bytes()[1..].to_vec())
            .collect();
        assert_eq!(names.concat(), expected);
        let scan = |limit| red_sea_dir_names(&m.cx, m.dv, (start / 512) as i64, limit);
        let [dirs, files] = scan(LIMIT).unwrap().unwrap();
        assert_eq!(dirs, [b"x"]);
        assert_eq!(files.len(), LIMIT);
        let fits = |limit, room| {
            red_sea_tree_fits(&m.cx, m.dv, (start / 512) as i64, limit, room, |name| {
                klib::app::file(name).is_ok()
            })
        };
        // 4094 files, one directory and its one child share the rename budget.
        m.disk[next - 128 + 2] = 0;
        assert_eq!(fits(LIMIT, 4), Ok(true));
        assert_eq!(fits(LIMIT, 3), Ok(false)); // "/x/y" needs four bytes
        assert_eq!(fits(LIMIT - 1, 4), Ok(false));
        m.disk[next - 128 + 2] = b'x';
        m.disk[next + 2..next + 6].copy_from_slice(b".hid");
        let before = m.disk.clone();
        let checked = std::cell::Cell::new(0);
        let result = red_sea_tree_fits(&m.cx, m.dv, (start / 512) as i64, LIMIT, 75, |_| {
            checked.set(checked.get() + 1);
            true
        });
        assert_eq!(result, Ok(false)); // overflow before the unreadable tail
        assert_eq!(checked.get(), LIMIT);
        assert_eq!(m.disk, before);
        assert_eq!(scan(LIMIT), Ok(None)); // hidden, still a live file
        assert_eq!(scan(LIMIT + 4), Err(Throw::Drv)); // reaches the missing block
    }
}

/// Damaged images give errors, not panics or reads outside the disk.
#[test]
fn damaged_images() {
    let files = small_tree();
    let good = image("damaged", &files, "1");
    // The entry of a file or directory: its name field is two bytes into it.
    let entry = |name: &str| {
        let mut field = name.as_bytes().to_vec();
        field.resize(38, 0);
        good.windows(38).position(|w| w == field).unwrap() - 2
    };
    let with = |at: usize, val: i64| {
        let mut bad = good.clone();
        bad[at..at + 8].copy_from_slice(&val.to_le_bytes());
        machine(bad, 0)
    };
    let (clus, size) = (40, 48);
    for c in [
        -1,
        -2,
        1 << 40,
        i64::MAX,
        i64::MIN,
        (good.len() / 512) as i64 - 1,
    ] {
        let m = with(entry("Big.BIN") + clus, c).unwrap();
        assert_eq!(m.read("/Big.BIN"), Err(Throw::Drv), "cluster {c}");
        // SAFETY: the machine is set up.
        unsafe {
            assert_eq!(
                copy_single(&m.cx, b"/Big.BIN", b"/Copy.BIN"),
                Err(Throw::Drv),
                "cluster {c}"
            );
            assert_eq!(
                del(&m.cx, b"/Big.BIN", false, false),
                Err(Throw::Drv),
                "cluster {c}"
            );
        }
    }
    for s in [good.len() as i64, i64::MAX, -1, i64::MIN] {
        let m = with(entry("Big.BIN") + size, s).unwrap();
        assert_eq!(m.read("/Big.BIN"), Err(Throw::Drv), "size {s}");
        // SAFETY: the machine is set up.
        unsafe {
            assert!(
                s == -1 || file_write(&m.cx, b"/Big.BIN", b"new", 0, 0).is_err(),
                "size {s}"
            )
        };
    }
    // A directory that is its own child, its own grandchild, or the root.
    let own = i64::from_le_bytes(good[entry("Sub") + clus..][..8].try_into().unwrap());
    let root = i64::from_le_bytes(good[24..32].try_into().unwrap());
    for c in [own, root] {
        let m = with(entry("Deep") + clus, c).unwrap();
        assert_eq!(m.list("/*", RECURSE_FILES).err(), Some(Throw::Drv));
        assert_eq!(m.cur_dir(), "/");
        assert!(m.read("/Sub/Deep/Deep/Deep/B.HC").is_ok());
        assert_eq!(m.read("/A.HC").unwrap().as_ref(), files.get("/A.HC"));
    }
    // A directory with a size no drive holds, and one without an end.
    for s in [0, 511, -512, i64::MAX, good.len() as i64] {
        let m = with(own as usize * 512 + size, s).unwrap();
        assert_eq!(m.read("/Sub/B.HC"), Err(Throw::Drv), "size {s}");
        assert_eq!(
            m.list("/*", RECURSE_FILES).err(),
            Some(Throw::Drv),
            "size {s}"
        );
    }
    let mut bad = good.clone();
    let many =
        i64::from_le_bytes(good[entry("Many") + clus..][..8].try_into().unwrap()) as usize * 512;
    for e in bad[many..many + 3 * 512].chunks_mut(64) {
        e[2] = b'x';
    }
    let m = machine(bad, 0).unwrap();
    assert_eq!(m.list("/Many/*", 0).unwrap().len(), 24);
    // SAFETY: the machine is set up.
    unsafe {
        assert_eq!(
            file_write(&m.cx, b"/Many/New.HC", b"new", 0, 0),
            Err(Throw::Drv)
        )
    };
    // A compressed file shorter than its header, and one that claims more than it holds.
    let packed = entry("Packed.DD.Z");
    for s in [0, 5, 16, 17, 100] {
        assert_eq!(
            with(packed + size, s).unwrap().read("/Sub/Packed.DD"),
            Err(Throw::Compress),
            "size {s}"
        );
    }
    let data = i64::from_le_bytes(good[packed + clus..][..8].try_into().unwrap()) as usize * 512;
    for (at, val) in [
        (0, i64::MAX),
        (0, 3),
        (8, 1 << 40),
        (8, -1),
        (16, 0),
        (16, 9),
    ] {
        assert_eq!(
            with(data + at, val).unwrap().read("/Sub/Packed.DD"),
            Err(Throw::Compress),
            "{at} {val}"
        );
    }
    // The boot block: drive size, root, bitmap size, signature.
    for (at, val) in [
        (16, i64::MAX),
        (16, 0),
        (16, -5),
        (32, 0),
        (32, 1 << 50),
        (32, -1),
    ] {
        assert_eq!(with(at, val).err(), Some(Throw::Drv), "{at} {val}");
    }
    for r in [-1, 1, 1 << 40, own] {
        let m = with(24, r).unwrap();
        assert!(
            m.read("/A.HC").is_err() || m.read("/A.HC") == Ok(None),
            "root {r}"
        );
        // SAFETY: the machine is set up.
        unsafe {
            let _ = file_write(&m.cx, b"/Sub/New.HC", b"new", 0, 0);
        }
    }
    // Any damage to the first blocks: every call returns.
    let mut x = 1u32;
    let mut rnd = |n: usize| {
        x = x.wrapping_mul(1103515245).wrapping_add(12345);
        (x >> 8) as usize % n
    };
    for round in 0..300 {
        let mut bad = good.clone();
        for _ in 0..1 + round % 6 {
            let at = if round % 3 == 0 {
                rnd(64)
            } else {
                512 + rnd(12 * 512)
            };
            bad[at] = if round % 2 == 0 {
                rnd(256) as u8
            } else {
                bad[at] ^ 1 << rnd(8)
            };
        }
        let Ok(m) = machine(bad, 0) else { continue };
        let _ = m.list("/*", RECURSE_FILES);
        for name in files.keys() {
            let _ = m.read(name);
        }
        // SAFETY: the machine is set up.
        unsafe {
            let cx = &m.cx;
            let _ = file_write(cx, b"/Sub/Deep/New/W.DD.Z", &good[..3000], 0, 0);
            let _ = dir_mk(cx, b"/Many/Dir", 9);
            let _ = copy_single(cx, b"/Big.BIN", b"/Sub/Big2.BIN");
            let _ = del(cx, b"/Many/*", false, true);
            let _ = file_write(cx, b"/Big.BIN", &good[..9000], 0, 0);
        }
        let _ = m.list("/*", RECURSE_FILES);
    }
}

/// `tests/ref/DskOps.txt` is what `tools/scripts/probes/DskOpsRef.HC` printed on the
/// reference machine after writing, copying and deleting files in a new directory `/T`
/// of its RedSea drive. The same calls here, on a RAM disk that `RedSeaFmt` made, must
/// give the same lines.
#[test]
fn reference_operations() {
    let m = machine(vec![0; 2 << 20], 0).unwrap();
    let cx = &m.cx;
    let do_buf: Vec<u8> = (0..4096usize)
        .map(|i| b'a' + (i * i % 7) as u8 + (i / 500) as u8)
        .collect();
    let hash = |b: &[u8]| {
        b.iter()
            .fold(0u32, |h, &b| h.wrapping_mul(33).wrapping_add(b as u32))
    };
    // SAFETY: every pointer passed is a NUL-terminated string.
    let text = |p: *const u8| unsafe { String::from_utf8_lossy(klib::cstr(p)).into_owned() };
    fn tree(de: *mut CDirEntry, out: &mut String) {
        // SAFETY: the nodes of a `FilesFind` tree are live.
        unsafe {
            let mut de = de;
            while !de.is_null() {
                let name = String::from_utf8_lossy(klib::cstr((*de).full_name)).into_owned();
                *out += &format!("{}:{:X}:{}", &name[2..], { (*de).attr }, { (*de).size });
                if !(*de).sub.is_null() {
                    *out += "{";
                    tree((*de).sub, out);
                    *out += "}";
                }
                if !(*de).next.is_null() {
                    *out += "|";
                }
                de = (*de).next;
            }
        }
    }
    let mut got = Vec::new();
    // SAFETY: the machine is set up; every result is checked for null before it is read.
    unsafe {
        let write = |name: &str, data: &[u8]| file_write(cx, name.as_bytes(), data, 0, 0).unwrap();
        let copy = |f1: &str, f2: &str| copy_single(cx, f1.as_bytes(), f2.as_bytes()).unwrap();
        dir_mk(cx, b"T", 0).unwrap();
        cd(cx, Some(b"T"), false).unwrap();
        write("A.TXT", b"hello");
        write("B.DD.Z", &do_buf[..3000]);
        write("Empty.HC", b"");
        dir_mk(cx, b"Sub", 0).unwrap();
        write("Sub/C.HC", &do_buf[..513]);
        write("Sub/Deep/D.HC.Z", &do_buf[..100]);
        write("Sub/Deep/E.TXT", &do_buf[..2000]);
        for i in 0..12 {
            write(&format!("Many/F{i:02}.HC"), &do_buf[..i * 50]);
        }
        copy("A.TXT", "Sub/A2.TXT");
        copy("B.DD.Z", "B2.DD");
        copy("B2.DD", "Sub/B3.DD.Z");
        copy("Sub/C.HC", "C2.HC");
        copy("Empty.HC", "Sub/Empty2.HC");
        copy("Nope.HC", "Sub/Nope2.HC");
        write("A.TXT", b"rewritten");
        got.push(format!(
            "Del={}",
            del(cx, b"Many/F0*.HC;!*5*", false, false).unwrap()
        ));
        dir_mk(cx, b"Many/Dir", 20).unwrap();

        let find = |mask: &str, flags: i64| {
            let de = files_find(cx, mask.as_bytes(), flags).unwrap();
            let mut line = format!("FilesFind([{mask}],{flags:X})=");
            tree(de, &mut line);
            dir_tree_del(de);
            line
        };
        let (r, files, dirs) = (FUF_RECURSE, FUF_JUST_FILES, FUF_JUST_DIRS);
        for (mask, flags) in [
            ("*", 0),
            ("*", r),
            ("*", r | files),
            ("*", r | FUF_FLATTEN_TREE),
            ("*", dirs),
            ("*", r | dirs),
            ("*", files),
            ("*.HC*;!C*", r | files),
            ("*", r | files | FUF_JUST_TXT),
            ("*", r | files | FUF_JUST_SRC),
            ("Sub/*.TXT", 0),
            ("Sub/*.HC;*.TXT", r),
            ("Sub", 0),
            ("Sub/Deep", files),
            ("D:/T/Many/*5*", 0),
            ("/T/Many/Dir", 0),
            ("A.TXT", FUF_SINGLE),
            ("Sub", FUF_SINGLE),
            ("Nope", FUF_SINGLE),
            ("Nope/*", 0),
            ("Nope", 0),
        ] {
            got.push(find(&mask.replace("D:", "B:"), flags).replace("B:", "D:"));
        }
        let (z, up) = (FUF_Z_OR_NOT_Z, FUF_SCAN_PARENTS);
        for (name, flags) in [
            ("A.TXT", 0),
            ("B.DD", 0),
            ("B.DD", z),
            ("B.DD.Z", z),
            ("B2.DD.Z", z),
            ("Sub", files),
            ("Sub", dirs),
            ("Sub/Deep/A.TXT", up),
            ("Sub/Deep/B.DD", up | z),
            ("Sub/Deep/Nope", up),
            ("/T/Sub/C.HC", 0),
            ("D:/T/Sub/../A.TXT", 0),
            ("Q:/x", 0),
            ("Sub/Deep", 0),
            (".", 0),
            ("..", 0),
            ("Many/F05.HC", files),
            ("", 0),
        ] {
            let mut de: CDirEntry = std::mem::zeroed();
            let found = file_find(cx, name.replace("D:", "B:").as_bytes(), &mut de, flags).unwrap();
            got.push(
                format!("FileFind([{name}],{flags:X})=")
                    + &if found {
                        let line = format!(
                            "[{}],[{}],{:X},{}",
                            &text(de.full_name)[2..],
                            text(de.name.as_ptr()),
                            { de.attr },
                            { de.size }
                        );
                        free(de.full_name);
                        line
                    } else {
                        "0".into()
                    },
            );
        }
        let read = |name: &str| {
            let (mut size, mut attr) = (0, 0);
            let b = file_read(cx, name.as_bytes(), Some(&mut size), Some(&mut attr)).unwrap();
            if b.is_null() {
                return format!("FileRead([{name}])=0");
            }
            let line = format!(
                "FileRead([{name}])={size},{attr:X},{:X}",
                hash(std::slice::from_raw_parts(b, size as usize))
            );
            free(b);
            line
        };
        for name in [
            "A.TXT",
            "B.DD",
            "B.DD.Z",
            "B2.DD",
            "B2.DD.Z",
            "Sub/B3.DD",
            "Sub/Deep/D.HC",
            "Sub/Deep/A.TXT",
            "Sub/Deep/B2.DD.Z",
            "Nope",
            "Empty.HC",
            "Sub/Empty2.HC",
            "Many/F11.HC",
            "Sub",
        ] {
            got.push(read(name));
        }
        for name in [
            "Sub",
            "Sub/Deep",
            "A.TXT",
            "Nope",
            "D:/T",
            "/",
            "Sub/Nope/..",
        ] {
            got.push(format!(
                "IsDir([{name}])={}",
                is_dir(cx, name.replace("D:", "B:").as_bytes()).unwrap() as i64
            ));
        }
        for (dirname, name, ext) in [
            ("Sub/Deep/E.TXT", None, ""),
            ("Sub/Deep", Some("A"), "TXT"),
            ("Sub/Deep", None, "HC"),
            ("Sub/Deep", Some("C"), "HC"),
            ("Sub/Deep", Some("Nope"), ".X"),
            ("Nope/Zip", Some("A"), "TXT"),
            ("Sub/Deep/E.TXT", Some("B.DD"), "Z"),
        ] {
            let st = dir_file(
                cx,
                dirname.as_bytes(),
                name.map(str::as_bytes),
                ext.as_bytes(),
            )
            .unwrap();
            got.push(format!(
                "DirFile([{dirname}],[{}],[{ext}])=[{}]",
                name.unwrap_or(""),
                &text(st)[2..]
            ));
            free(st);
        }
        for (name, flags) in [("B.DD", z), ("Sub/Deep/A.TXT", up), ("Nope.X", z)] {
            let st = file_name_abs(cx, name.as_bytes(), flags).unwrap();
            got.push(format!(
                "FileNameAbs([{name}],{flags:X})=[{}]",
                &text(st)[2..]
            ));
            free(st);
        }
        for (name, make_dirs) in [
            ("Sub/Deep", false),
            ("../Nope", false),
            ("/T/Many", false),
            ("..", false),
            ("NewDir/X", true),
            ("../../A.TXT", false),
            ("", false),
            ("D:/T", false),
        ] {
            let res = cd(cx, Some(name.replace("D:", "B:").as_bytes()), make_dirs).unwrap();
            got.push(format!(
                "Cd([{name}],{})={},[{}]",
                make_dirs as i64,
                res as i64,
                m.cur_dir()
            ));
        }
        let all = files_find(cx, b"*", r).unwrap();
        for name in [
            "/T/Sub/Deep/E.TXT",
            "/T/Sub",
            "/T/Nope",
            "/T/Many/Dir",
            "/T/Sub/Deep/Nope",
        ] {
            let de = cd2dir_entry(all, format!("B:{name}").as_bytes());
            let res = if de.is_null() {
                "0".into()
            } else {
                format!("[{}]", text((*de).name.as_ptr()))
            };
            got.push(format!("Cd2DirEntry([{name}])={res}"));
        }
        dir_tree_del(all);

        let mut buf = [0u8; 512];
        let f = fopen(cx, b"Open.BIN", b"w", 3).unwrap();
        for (blk, cnt, at) in [(FFB_NEXT_BLK, 2, 0), (FFB_NEXT_BLK, 2, 1024), (2, 1, 1024)] {
            let blk_name = if blk == FFB_NEXT_BLK {
                "next".to_string()
            } else {
                blk.to_string()
            };
            got.push(format!(
                "FBlkWrite({blk_name},{cnt})={}",
                fblk_write(cx, f, do_buf[at..].as_ptr(), blk, cnt).unwrap() as i64
            ));
        }
        fclose(cx, f).unwrap();
        got.push(read("Open.BIN"));
        let f = fopen(cx, b"Open.BIN", b"r", 0).unwrap();
        got.push(format!("FOpen(r)={},{}", { (*f).max_blk }, {
            (*f).de.size
        }));
        let res = fblk_read(cx, f, buf.as_mut_ptr(), 1, 1).unwrap();
        got.push(format!("FBlkRead(1,1)={},{:X}", res as i64, hash(&buf)));
        let res = fblk_read(cx, f, buf.as_mut_ptr(), FFB_NEXT_BLK, 1).unwrap();
        got.push(format!("FBlkRead(next,1)={},{:X}", res as i64, hash(&buf)));
        got.push(format!(
            "FBlkRead(3,1)={}",
            fblk_read(cx, f, buf.as_mut_ptr(), 3, 1).unwrap() as i64
        ));
        got.push(format!(
            "FBlkWrite(0,1)={}",
            fblk_write(cx, f, buf.as_ptr(), 0, 1).unwrap() as i64
        ));
        fclose(cx, f).unwrap();
        got.push(format!(
            "FOpen(Nope.BIN)={}",
            fopen(cx, b"Nope.BIN", b"r", 0).unwrap() as usize
        ));
        let f = fopen(cx, b"A.TXT", b"w+", 0).unwrap();
        got.push(format!("FOpen(w+)={},{}", { (*f).max_blk }, {
            (*f).de.size
        }));
        got.push(format!(
            "FBlkWrite(0,1)={}",
            fblk_write(cx, f, do_buf.as_ptr(), 0, 1).unwrap() as i64
        ));
        got.push(format!(
            "FBlkWrite(1,1)={}",
            fblk_write(cx, f, do_buf.as_ptr(), 1, 1).unwrap() as i64
        ));
        fclose(cx, f).unwrap();
        got.push(read("A.TXT"));
        got.push(find("*", r));
    }
    let want: Vec<&str> = include_str!("ref/DskOps.txt").lines().collect();
    for (g, w) in got.iter().zip(&want) {
        assert_eq!(g, w);
    }
    assert_eq!(got.len(), want.len());
    extract(&m, "ops"); // the extractor reads what the calls left
}

/// Drive letters, the block and cluster calls, and a second RAM drive that `BlkDevInit`
/// allocates and formats.
#[test]
fn drives_and_clusters() {
    let m = machine(image("drives", &small_tree(), "1"), 0).unwrap();
    let (cx, dv, data) = (&m.cx, m.dv, noise(3 * 512));
    let blks = (m.disk.len() / 512) as i64;
    // SAFETY: the machine is set up; buffers hold the blocks that are read and written.
    unsafe {
        assert_eq!(drv2let(cx, null_mut()), Ok(b'B'));
        for l in [0, b'b', b':', b'~'] {
            assert_eq!(let2drv(cx, l), Ok(dv));
        }
        assert_eq!(let2drv(cx, b'A'), Err(Throw::Drv));
        assert_eq!(let2drv(cx, b'1'), Err(Throw::Drv));
        assert_eq!(drv_next_free_let(cx, b'A'), Ok(b'A'));
        assert_eq!(drv_next_free_let(cx, b'B'), Err(Throw::Drv)); // the next free letter is not a RAM drive
        assert_eq!(
            blk_dev_next_free_slot(cx, b'C', BDT_RAM),
            Err(Throw::BlkDev)
        );
        let bd = let2blk_dev(cx, 0).unwrap();
        assert_eq!(drv_is_writable(cx, b'B'), Ok(bd));
        (*bd).flags |= BDF_READ_ONLY as u32;
        assert_eq!(drv_is_writable(cx, b'B'), Err(Throw::Drv));
        assert_eq!(file_write(cx, b"/X.TXT", b"x", 0, 0), Err(Throw::BlkDev));
        (*bd).flags &= !(BDF_READ_ONLY as u32);

        let mut buf = [0u8; 512];
        let c = clus_alloc(cx, dv, 0, 3, false).unwrap();
        assert_eq!(
            (clus2blk(dv, c), clus_num_next(dv, c, 2)),
            (Ok(c), Ok(c + 2))
        );
        assert_eq!(clus_write(cx, dv, data.as_ptr(), c, 3), Ok(0));
        assert_eq!(clus_read(cx, dv, buf.as_mut_ptr(), c + 1, 1), Ok(c + 2));
        assert_eq!(buf, data[512..1024]);
        assert_eq!(m.disk[(c as usize + 1) * 512..][..512], buf);
        for (blk, cnt) in [
            (blks, 1),
            (blks - 1, 2),
            (-1, 1),
            (0, i64::MAX),
            (i64::MAX, 1),
        ] {
            assert_eq!(
                blk_read(cx, dv, buf.as_mut_ptr(), blk, cnt),
                Err(Throw::Drv),
                "{blk} {cnt}"
            );
            assert_eq!(
                blk_write(cx, dv, buf.as_ptr(), blk, cnt),
                Err(Throw::Drv),
                "{blk} {cnt}"
            );
        }
        assert_eq!(blk_read(cx, dv, null_mut(), -5, 0), Ok(true));
        red_sea_free_clus(cx, dv, c, 3).unwrap();
        assert_eq!(clus_alloc(cx, dv, 0, 3, true), Ok(c));
        assert_eq!(clus_alloc(cx, dv, 0, blks, true), Err(Throw::Drv)); // more than is free
        assert_eq!(red_sea_free_clus(cx, dv, blks - 1, 2), Err(Throw::Drv));
        assert_eq!(red_sea_free_clus(cx, dv, 0, 5), Ok(()));

        assert_eq!(cd(cx, Some(b"/Sub"), false), Ok(true));
        dsk_chg(cx, b'B').unwrap();
        assert_eq!(m.cur_dir(), "/");

        let bd2 = blk_dev_next_free_slot(cx, b'A', BDT_RAM).unwrap();
        (*bd2).max_blk = 1999;
        (*bd2).bd_signature = BD_SIGNATURE_VAL as u32;
        let dv2 = drv_make_free_slot(cx, b'A').unwrap();
        (*dv2).bd = bd2;
        (*dv2).dv_signature = DRV_SIGNATURE_VAL as u32;
        assert_eq!(drv(cx, b'A'), Ok(true));
        assert!((*bd2).max_blk >= 1999 && !(*bd2).RAM_dsk.is_null());
        assert!(matches!(file_write(cx, b"F.TXT", &data, 0, 0), Ok(c) if c > 0));
        assert_eq!(cd(cx, Some(b"B:/Sub"), false), Ok(true));
        assert_eq!(copy_single(cx, b"A:/F.TXT", b"F2.TXT"), Ok(true));
        assert_eq!(m.read("B:/Sub/F2.TXT").unwrap(), Some(data.clone()));
        let st = dir_cur(cx.fs, (*cx.fs).data_heap).unwrap();
        assert_eq!(klib::cstr(st), b"B:/Sub");
        free(st);
        red_sea_fmt(cx, b'A', false).unwrap();
        assert_eq!(m.read("A:/F.TXT").unwrap(), None);
        assert_eq!(m.list("A:/*", 0).unwrap().len(), 2);
        assert_eq!(m.cur_dir(), "/Sub");
        let disk2 = (*bd2).RAM_dsk;
        blk_dev_del(cx, bd2).unwrap();
        free(disk2); // `BlkDevDel` leaves the disk allocated
        assert_eq!(let2drv(cx, b'A'), Err(Throw::Drv));
    }
}

/// Writes a GPT of 128 entries around `parts` (first block, last block, type byte), the
/// way UEFI 2.10 section 5.3 lays it out. Independent of `klib::gpt`'s own test builder.
fn write_gpt(disk: &mut [u8], parts: &[(u64, u64, u8)]) {
    let last = (disk.len() / 512) as u64 - 1;
    let mut arr = vec![0u8; 128 * 128];
    for (i, &(s, e, t)) in parts.iter().enumerate() {
        let en = &mut arr[i * 128..][..128];
        en[..16].fill(t);
        en[16] = i as u8 + 1;
        en[32..40].copy_from_slice(&s.to_le_bytes());
        en[40..48].copy_from_slice(&e.to_le_bytes());
    }
    let crc = klib::gpt::crc32(&[&arr]);
    disk[446 + 4] = 0xEE;
    disk[446 + 8..446 + 12].copy_from_slice(&1u32.to_le_bytes());
    disk[446 + 12..446 + 16].copy_from_slice(&(last as u32).to_le_bytes());
    disk[510..512].copy_from_slice(&[0x55, 0xAA]);
    for (lba, alt, alba) in [(1, last, 2), (last, 1, last - 32)] {
        disk[alba as usize * 512..][..arr.len()].copy_from_slice(&arr);
        let h = &mut disk[lba as usize * 512..][..512];
        h[..8].copy_from_slice(b"EFI PART");
        h[8..12].copy_from_slice(&0x0001_0000u32.to_le_bytes());
        h[12..16].copy_from_slice(&92u32.to_le_bytes());
        for (at, v) in [(24, lba), (32, alt), (40, 34), (48, last - 33), (72, alba)] {
            h[at..at + 8].copy_from_slice(&v.to_le_bytes());
        }
        h[56..72].fill(0xD1);
        h[80..84].copy_from_slice(&128u32.to_le_bytes());
        h[84..88].copy_from_slice(&128u32.to_le_bytes());
        h[88..92].copy_from_slice(&crc.to_le_bytes());
        let hcrc = klib::gpt::crc32(&[&h[..16], &[0; 4], &h[20..92]]);
        h[16..20].copy_from_slice(&hcrc.to_le_bytes());
    }
}

/// Blocks of the G-redsea disk: RedSea partition 2 from START to END, last block BLOCKS - 1.
const BLOCKS: u64 = 8192;
const START: u64 = 2048;
const END: u64 = 6143;

/// The small tree in a RedSea file system that `BlkDevInit` formatted in place at block
/// START of a device ending at END (cluster numbers are absolute blocks), inside a GPT of
/// BLOCKS blocks whose partition 2 covers it.
fn gpt_redsea_disk() -> (Tree, Vec<u8>) {
    let files = small_tree();
    let m = machine(vec![0; (END + 1) as usize * 512], START as i64).unwrap();
    for (name, data) in &files {
        // `FileWrite` compresses a `.Z` name itself; the tree holds the stored bytes.
        let raw = if name.ends_with(".Z") {
            klib_expand(data)
        } else {
            data.clone()
        };
        // SAFETY: the machine is set up.
        let n = unsafe { file_write(&m.cx, name.as_bytes(), &raw, 0, 0) };
        assert!(matches!(n, Ok(c) if c != 0), "{name}");
    }
    let mut disk = vec![0u8; BLOCKS as usize * 512];
    disk[..m.disk.len()].copy_from_slice(&m.disk);
    write_gpt(&mut disk, &[(64, 127, 0x11), (START, END, 0x22)]);
    (files, disk)
}

/// A second RAM device, letter A, holding `disk`, its drives mounted by `gpt_drvs_add`
/// from what `blk::drives` finds. Returns the device and the number of drives mounted.
fn gpt_device(m: &Machine, disk: &mut [u8]) -> (*mut CBlkDev, i64) {
    use klib::blk::{Dev, drives, read_mem};
    let dev = Dev {
        blk_size: 512,
        blocks: (disk.len() / 512) as u64,
        read_only: false,
    };
    let ds = drives(&dev, |lba, buf| read_mem(&dev, disk, lba, buf).is_ok()).unwrap();
    // SAFETY: the machine is set up; `disk` outlives the device in every test.
    unsafe {
        let bd = blk_dev_next_free_slot(&m.cx, b'A', BDT_RAM).unwrap();
        (*bd).RAM_dsk = disk.as_mut_ptr();
        (*bd).max_blk = (disk.len() / 512) as i64 - 1;
        (*bd).bd_signature = BD_SIGNATURE_VAL as u32;
        let n = gpt_drvs_add(&m.cx, bd, &ds).unwrap();
        (bd, n)
    }
}

/// The production mount of a GPT RAM device: drive A gets the partition's window, reads
/// every file, and cannot reach blocks outside the partition.
#[test]
fn gpt_drive_mount() {
    let (files, mut disk) = gpt_redsea_disk();
    let m = machine(vec![0; 2 << 20], 0).unwrap();
    let (bd, n) = gpt_device(&m, &mut disk);
    assert_eq!(n, 1);
    // SAFETY: the machine is set up; the buffer holds one block.
    unsafe {
        let dv = let2drv(&m.cx, b'A').unwrap();
        assert_eq!(
            ((*dv).bd, (*dv).drv_offset, (*dv).size, (*dv).prt_num),
            (bd, 2048, 4096, 1)
        );
        assert_eq!((*bd).flags as i64 & BDF_READ_ONLY, 0);
        let mut b = [0u8; 512];
        assert_eq!(
            blk_read(&m.cx, dv, b.as_mut_ptr(), START as i64 - 1, 1),
            Err(Throw::Drv)
        );
        assert_eq!(
            blk_read(&m.cx, dv, b.as_mut_ptr(), END as i64 + 1, 1),
            Err(Throw::Drv)
        );
        assert_eq!(blk_read(&m.cx, dv, b.as_mut_ptr(), END as i64, 1), Ok(true));
        assert_eq!(drv(&m.cx, b'A'), Ok(true));
    }
    check_reads(&m, &files);
    // Drive B, the RAM disk of the machine, is unchanged.
    // SAFETY: the machine is set up.
    assert_eq!(unsafe { drv(&m.cx, b'B') }, Ok(true));
    assert_eq!(m.list("/*", 0).unwrap().len(), 2);
}

/// `BlkDevInit` never formats a GPT disk, even after HolyC code clears
/// `BDF_INITIALIZED` as `DskPrt` does (Adam/ABlkDev/DskPrt.HC:155).
#[test]
fn gpt_device_never_formatted() {
    let (_, mut disk) = gpt_redsea_disk();
    let m = machine(vec![0; 2 << 20], 0).unwrap();
    let (bd, _) = gpt_device(&m, &mut disk);
    // SAFETY: the machine is set up; `disk` outlives the device.
    unsafe {
        let dv = let2drv(&m.cx, b'A').unwrap();
        // With a valid boot block, the drive is initialised again from it.
        (*bd).flags &= !(BDF_INITIALIZED as u32);
        assert_eq!(blk_dev_init(&m.cx, bd), Ok(true));
        assert_eq!(((*dv).drv_offset, (*dv).size), (2048, 4096));
        // With a damaged one, the original would format the whole device.
        disk[START as usize * 512 + 3] = 0;
        let before = disk.clone();
        (*bd).flags &= !(BDF_INITIALIZED as u32);
        assert_eq!(blk_dev_init(&m.cx, bd), Err(Throw::BlkDev));
        assert_eq!(((*dv).drv_offset, (*dv).size), (2048, 4096));
        assert!(disk == before);
    }
}

/// A degraded table mounts read-only: reads work, writes are refused.
#[test]
fn gpt_degraded_read_only() {
    let (files, mut disk) = gpt_redsea_disk();
    disk[512 + 16] ^= 1; // the primary header's CRC
    let m = machine(vec![0; 2 << 20], 0).unwrap();
    let (bd, n) = gpt_device(&m, &mut disk);
    assert_eq!(n, 1);
    // SAFETY: the machine is set up; the buffer holds one block.
    unsafe {
        assert_ne!((*bd).flags as i64 & BDF_READ_ONLY, 0);
        assert_eq!(drv(&m.cx, b'A'), Ok(true));
        check_reads(&m, &files);
        let dv = let2drv(&m.cx, b'A').unwrap();
        let b = [0u8; 512];
        assert_eq!(
            blk_write(&m.cx, dv, b.as_ptr(), START as i64, 1),
            Err(Throw::BlkDev)
        );
        assert!(file_write(&m.cx, b"/New.TXT", b"x", 0, 0).is_err());
        // PR81-F1: the degraded state is Rust-owned; HolyC flags cannot lift it.
        (*bd).flags |= BDF_READ_ONLY_OVERRIDE as u32;
        (*bd).flags &= !(BDF_READ_ONLY as u32);
        let before = disk.clone();
        assert_eq!(
            blk_write(&m.cx, dv, b.as_ptr(), END as i64, 1),
            Err(Throw::BlkDev)
        );
        assert!(file_write(&m.cx, b"/New.TXT", b"x", 0, 0).is_err());
        assert!(disk == before);
    }
}

/// PR81-F2: a drive mounted from a partition never reaches past it, whatever its HolyC
/// fields or its boot block say, and even after `BDF_INITIALIZED` is cleared.
#[test]
fn gpt_bound_holds() {
    let (_, mut disk) = gpt_redsea_disk();
    let m = machine(vec![0; 2 << 20], 0).unwrap();
    let (bd, _) = gpt_device(&m, &mut disk);
    // SAFETY: the machine is set up; the buffers hold one block; `disk` outlives the device.
    unsafe {
        let dv = let2drv(&m.cx, b'A').unwrap();
        let mut b = [0u8; 512];
        // HolyC code widens the drive: the first sector past the partition stays out of reach.
        (*dv).size = BLOCKS as i64 - START as i64;
        assert_eq!(
            blk_read(&m.cx, dv, b.as_mut_ptr(), END as i64 + 1, 1),
            Err(Throw::Drv)
        );
        assert_eq!(
            blk_write(&m.cx, dv, b.as_ptr(), END as i64 + 1, 1),
            Err(Throw::Drv)
        );
        (*dv).drv_offset = 0;
        assert_eq!(blk_read(&m.cx, dv, b.as_mut_ptr(), 0, 1), Err(Throw::Drv));
        assert_eq!(blk_read(&m.cx, dv, b.as_mut_ptr(), END as i64, 1), Ok(true));
        // The boot block claims one sector more; re-initialising refuses it and keeps the window.
        let at = START as usize * 512 + 16; // `CRedSeaBoot.sects`
        disk[at..at + 8].copy_from_slice(&(END as i64 - START as i64 + 2).to_le_bytes());
        (*bd).flags &= !(BDF_INITIALIZED as u32);
        assert_eq!(blk_dev_init(&m.cx, bd), Err(Throw::Drv));
        assert_eq!((*bd).flags as i64 & BDF_INIT_IN_PROGRESS, 0); // PR81-N1
        assert_eq!(((*dv).drv_offset, (*dv).size), (START as i64, 4096));
        assert_eq!(
            blk_read(&m.cx, dv, b.as_mut_ptr(), END as i64 + 1, 1),
            Err(Throw::Drv)
        );
        // A copy of the drive outside the slots has no bound and gets nothing from the device.
        let mut copy = *dv;
        assert_eq!(
            blk_read(&m.cx, &mut copy, b.as_mut_ptr(), START as i64, 1),
            Err(Throw::Drv)
        );
        // Deleting the device drops its bounds.
        blk_dev_del(&m.cx, bd).unwrap();
        assert!((*m.cx.bounds).iter().all(|b| *b == Bound::NONE));
    }
}

/// HolyC code frees slot A with `DrvMakeFreeSlot` and rebuilds it on the GPT device over
/// the whole disk, with `BDF_READ_ONLY_OVERRIDE` set.
unsafe fn rebuild_whole(m: &Machine, bd: *mut CBlkDev) -> *mut CDrv {
    // SAFETY: the machine is set up; slot A is a drive.
    unsafe {
        let dv = drv_make_free_slot(&m.cx, b'A').unwrap();
        (*dv).bd = bd;
        (*dv).drv_offset = 0;
        (*dv).size = BLOCKS as i64;
        (*dv).fs_type = FSt_REDSEA as u16;
        (*dv).dv_signature = DRV_SIGNATURE_VAL as u32;
        (*bd).flags |= BDF_READ_ONLY_OVERRIDE as u32;
        dv
    }
}

/// PR81-F3: freeing a partition drive's slot does not free its bound. The rebuilt drive
/// reaches neither block 0 nor the block past the partition, a read-only bound still
/// refuses writes, a mount that refused its drive keeps the device bounded, and another
/// device cannot take a slot that still holds a bound.
#[test]
fn gpt_bound_survives_free_slot() {
    use klib::blk::{Dev, drives, read_mem};
    let (_, mut disk) = gpt_redsea_disk();
    let m = machine(vec![0; 2 << 20], 0).unwrap();
    let (bd, _) = gpt_device(&m, &mut disk);
    let b = [0x5Au8; 512];
    // SAFETY: the machine is set up; the buffer holds one block; `disk` outlives the device.
    unsafe {
        let before = disk.clone();
        let dv = rebuild_whole(&m, bd);
        assert_eq!(blk_write(&m.cx, dv, b.as_ptr(), 0, 1), Err(Throw::Drv));
        assert_eq!(
            blk_write(&m.cx, dv, b.as_ptr(), END as i64 + 1, 1),
            Err(Throw::Drv)
        );
        assert!(disk == before);
        // Another device cannot be mounted into the slot that still holds the bound.
        let mut disk2 = before.clone();
        let dev = Dev {
            blk_size: 512,
            blocks: BLOCKS,
            read_only: false,
        };
        let ds = drives(&dev, |lba, buf| read_mem(&dev, &disk2, lba, buf).is_ok()).unwrap();
        (*dv).dv_signature = 0;
        let bd2 = blk_dev_next_free_slot(&m.cx, b'A', BDT_RAM).unwrap();
        (*bd2).RAM_dsk = disk2.as_mut_ptr();
        (*bd2).max_blk = BLOCKS as i64 - 1;
        (*bd2).bd_signature = BD_SIGNATURE_VAL as u32;
        assert_eq!(gpt_drvs_add(&m.cx, bd2, &ds), Err(Throw::Drv));
        assert_eq!((*m.cx.bounds)[0].bd, bd);
        let dv = rebuild_whole(&m, bd);
        assert_eq!(blk_write(&m.cx, dv, b.as_ptr(), 0, 1), Err(Throw::Drv));
        assert!(disk == before);
        // PR81-F4: with another free slot, the mount skips the bound one and takes that.
        (*dv).dv_signature = 0;
        drv_make_free_slot(&m.cx, b'B').unwrap();
        assert_eq!(gpt_drvs_add(&m.cx, bd2, &ds), Ok(1));
        let dv2 = let2drv(&m.cx, b'B').unwrap();
        assert_eq!(((*dv2).bd, (*dv2).drv_offset), (bd2, START as i64));
        assert_eq!((*bd2).first_drv_let, b'B');
        assert_eq!(((*m.cx.bounds)[0].bd, (*m.cx.bounds)[1].bd), (bd, bd2));
        let dv = rebuild_whole(&m, bd);
        assert_eq!(blk_write(&m.cx, dv, b.as_ptr(), 0, 1), Err(Throw::Drv));
        assert!(disk == before);
        // PR165-F1: with both RAM slots bound, a third RAM device does not spill into the
        // ATA letters past B.
        (*dv).dv_signature = 0;
        drv_make_free_slot(&m.cx, b'B').unwrap();
        let mut disk3 = before.clone();
        let bd3 = blk_dev_next_free_slot(&m.cx, b'A', BDT_RAM).unwrap();
        (*bd3).RAM_dsk = disk3.as_mut_ptr();
        (*bd3).max_blk = BLOCKS as i64 - 1;
        (*bd3).bd_signature = BD_SIGNATURE_VAL as u32;
        assert_eq!(gpt_drvs_add(&m.cx, bd3, &ds), Err(Throw::Drv));
        assert_eq!((*bd3).first_drv_let, b'A');
        assert!(
            (&(*m.cx.bounds))[2..].iter().all(|b| *b == Bound::NONE),
            "no bound past B"
        );
    }

    // A degraded, read-only table: the rebuilt drive still cannot write.
    let (_, mut disk) = gpt_redsea_disk();
    disk[512 + 16] ^= 1; // the primary header's CRC
    let m = machine(vec![0; 2 << 20], 0).unwrap();
    let (bd, _) = gpt_device(&m, &mut disk);
    // SAFETY: as above.
    unsafe {
        let before = disk.clone();
        let dv = rebuild_whole(&m, bd);
        (*dv).drv_offset = START as i64;
        (*dv).size = (END - START + 1) as i64;
        (*bd).flags &= !(BDF_READ_ONLY as u32);
        assert_eq!(
            blk_write(&m.cx, dv, b.as_ptr(), START as i64, 1),
            Err(Throw::BlkDev)
        );
        assert!(disk == before);
    }
}

/// A boot block that grew past its partition between `blk::drives` and the mount is not
/// mounted, the drive slot stays free, and the device stays bounded.
#[test]
fn gpt_mount_rechecks_size() {
    use klib::blk::{Dev, drives, read_mem};
    let (_, mut disk) = gpt_redsea_disk();
    let m = machine(vec![0; 2 << 20], 0).unwrap();
    let dev = Dev {
        blk_size: 512,
        blocks: BLOCKS,
        read_only: false,
    };
    let ds = drives(&dev, |lba, buf| read_mem(&dev, &disk, lba, buf).is_ok()).unwrap();
    let at = START as usize * 512 + 16; // `CRedSeaBoot.sects`
    disk[at..at + 8].copy_from_slice(&4097i64.to_le_bytes());
    // SAFETY: the machine is set up; `disk` outlives the device.
    unsafe {
        let bd = blk_dev_next_free_slot(&m.cx, b'A', BDT_RAM).unwrap();
        (*bd).RAM_dsk = disk.as_mut_ptr();
        (*bd).max_blk = BLOCKS as i64 - 1;
        (*bd).bd_signature = BD_SIGNATURE_VAL as u32;
        assert_eq!(gpt_drvs_add(&m.cx, bd, &ds), Ok(0));
        assert_eq!(let2drv(&m.cx, b'A'), Err(Throw::Drv));
        let before = disk.clone();
        let dv = rebuild_whole(&m, bd);
        let b = [0u8; 512];
        assert_eq!(blk_write(&m.cx, dv, b.as_ptr(), 0, 1), Err(Throw::Drv));
        assert!(disk == before);
    }
}

/// More RedSea partitions than letters of the device's type (#441): a RAM device has A and
/// B, so the first two are mounted, the third is left out, and the count is returned.
#[test]
fn gpt_mount_letters_run_out() {
    use klib::blk::{Dev, Drive, Fs, drives, read_mem};
    let (_, mut disk) = gpt_redsea_disk();
    let m = machine(vec![0; 2 << 20], 0).unwrap();
    let dev = Dev {
        blk_size: 512,
        blocks: BLOCKS,
        read_only: false,
    };
    let ds = drives(&dev, |lba, buf| read_mem(&dev, &disk, lba, buf).is_ok()).unwrap();
    let d = *ds.iter().find(|d| d.fs == Fs::RedSea).unwrap();
    // The one partition three times over: three drives that all fit and mount.
    let ds: Vec<Drive> = (1..=3).map(|index| Drive { index, ..d }).collect();
    // SAFETY: the machine is set up; `disk` outlives the device.
    unsafe {
        drv_make_free_slot(&m.cx, b'B').unwrap(); // the machine's own drive
        let bd = blk_dev_next_free_slot(&m.cx, b'A', BDT_RAM).unwrap();
        (*bd).RAM_dsk = disk.as_mut_ptr();
        (*bd).max_blk = BLOCKS as i64 - 1;
        (*bd).bd_signature = BD_SIGNATURE_VAL as u32;
        assert_eq!(gpt_drvs_add(&m.cx, bd, &ds), Ok(2));
        for (l, prt) in [(b'A', 1), (b'B', 2)] {
            let dv = let2drv(&m.cx, l).unwrap();
            assert_eq!(((*dv).bd, (*dv).prt_num), (bd, prt));
        }
        assert_eq!((*bd).first_drv_let, b'A');
        assert!((&(*m.cx.bounds))[2..].iter().all(|b| *b == Bound::NONE));
    }
}

/// Fixture G-redsea end to end: a RedSea file system formatted in place in GPT
/// partition 2 is found by `blk::drives`, mounted at its offset by `gpt_drvs_add`, and
/// read the same way by `redsea_extract.py`.
#[test]
fn gpt_redsea_partition() {
    use klib::blk::{Dev, Drive, Fs, drives, read_mem};
    let (files, mut disk) = gpt_redsea_disk();

    let dev = Dev {
        blk_size: 512,
        blocks: BLOCKS,
        read_only: false,
    };
    let ds = drives(&dev, |lba, buf| read_mem(&dev, &disk, lba, buf).is_ok()).unwrap();
    assert_eq!(ds[0].fs, Fs::Unknown);
    let want = Drive {
        index: 1,
        offset: START as i64,
        size: (END - START + 1) as i64,
        fs: Fs::RedSea,
        read_only: false,
    };
    assert_eq!(ds[1], want);

    let mut mounted = disk.clone();
    let m = machine(vec![0; 2 << 20], 0).unwrap();
    assert_eq!(gpt_device(&m, &mut mounted).1, 1);
    // SAFETY: the machine is set up.
    assert_eq!(unsafe { drv(&m.cx, b'A') }, Ok(true));
    check_reads(&m, &files);
    // As one RAM drive from block 0, where no RedSea boot block lies, `BlkDevInit`
    // refuses the GPT disk instead of formatting it.
    assert_eq!(machine(disk.clone(), 0).err(), Some(Throw::BlkDev));

    // The extractor follows an MBR record; give it one of type 0x88 at the partition.
    disk[446 + 4] = 0x88;
    disk[446 + 8..446 + 12].copy_from_slice(&(START as u32).to_le_bytes());
    let dir = tmp("gpt_redsea");
    std::fs::write(dir.join("img"), &disk).unwrap();
    py(
        "redsea_extract.py",
        &[&dir.join("img"), &dir.join("out"), Path::new("0")],
    );
    let (got, _) = host_tree(&dir.join("out"));
    let expanded: Tree = files
        .iter()
        .map(|(n, d)| match n.strip_suffix(".Z") {
            Some(base) => (base.to_string(), klib_expand(d)),
            None => (n.clone(), d.clone()),
        })
        .collect();
    assert!(got == expanded);
}

/// `ATARep` reports only registered ATA and ATAPI devices: signed slots of those types.
#[test]
fn counts_registered_ata_devices() {
    let task = zeroed::<CTask>(1);
    let cx = Ctx {
        fs: task,
        adam: task,
        blkdev: zeroed::<CBlkDevGlbls>(1),
        now: || 0,
        bounds: zeroed::<Bounds>(1),
        hw: None,
    };
    // SAFETY: the globals have `BLKDEVS_NUM` zeroed slots, leaked for the test.
    unsafe {
        (*cx.blkdev).blkdevs = zeroed(BLKDEVS_NUM as usize);
        let add = |drv_let: u8, r#type: i64, sign: bool| {
            let bd = blk_dev_next_free_slot(&cx, drv_let, r#type).unwrap();
            if sign {
                (*bd).bd_signature = BD_SIGNATURE_VAL as u32;
            }
        };
        assert_eq!(ata_blk_dev_cnt(&cx), 0);
        add(b'B', BDT_RAM, true);
        add(b'M', BDT_ISO_FILE_READ, true);
        assert_eq!(ata_blk_dev_cnt(&cx), 0);
        add(b'C', BDT_ATA, true);
        add(b'T', BDT_ATAPI, true);
        assert_eq!(ata_blk_dev_cnt(&cx), 2);
        add(b'D', BDT_ATA, false); // a free slot that holds an old type
        assert_eq!(ata_blk_dev_cnt(&cx), 2);
    }
}

/// A fake hardware device for `Ctx::hw`: per-thread storage, the requests it received,
/// and an error it returns when set.
struct Fake {
    disk: Vec<u8>,
    ops: Vec<(Op, i64, i64)>,
    fail: Option<Throw>,
}

thread_local! {
    static FAKE: std::cell::RefCell<Fake> = const {
        std::cell::RefCell::new(Fake { disk: Vec::new(), ops: Vec::new(), fail: None })
    };
}

/// `dsk::Hw` over [`FAKE`].
unsafe fn fake_io(_: *mut CBlkDev, op: Op, blk: i64, cnt: i64, buf: *mut u8) -> Result<(), Throw> {
    FAKE.with_borrow_mut(|f| {
        f.ops.push((op, blk, cnt));
        if let Some(e) = f.fail {
            return Err(e);
        }
        let (at, n) = (blk as usize * 512, cnt as usize * 512);
        // SAFETY: `klib::dsk` checked the range against the device; `buf` holds `cnt` blocks.
        unsafe {
            match op {
                Op::Read => buf.copy_from(f.disk[at..at + n].as_ptr(), n),
                Op::Write => f.disk[at..at + n].copy_from_slice(std::slice::from_raw_parts(buf, n)),
                Op::Flush => {}
            }
        }
        Ok(())
    })
}

/// The G-redsea disk on a fake `BDT_ATA` device, letter C, mounted by `gpt_drvs_add`.
fn fake_ata(m: &mut Machine) -> (Tree, *mut CBlkDev) {
    use klib::blk::{Dev, drives, read_mem};
    let (files, disk) = gpt_redsea_disk();
    let dev = Dev {
        blk_size: 512,
        blocks: BLOCKS,
        read_only: false,
    };
    let ds = drives(&dev, |lba, buf| read_mem(&dev, &disk, lba, buf).is_ok()).unwrap();
    FAKE.with_borrow_mut(|f| f.disk = disk);
    m.cx.hw = Some(fake_io);
    // SAFETY: the machine is set up; the device's storage is the fake's.
    unsafe {
        let bd = blk_dev_next_free_slot(&m.cx, b'C', BDT_ATA).unwrap();
        (*bd).max_blk = BLOCKS as i64 - 1;
        (*bd).bd_signature = BD_SIGNATURE_VAL as u32;
        assert_eq!(gpt_drvs_add(&m.cx, bd, &ds), Ok(1));
        (files, bd)
    }
}

/// A hardware device behind `Ctx::hw`: reads and file reads go to it within the
/// partition, `BlkWrite` is a write then a flush, a device error is the drive's
/// exception and stops the request, and requests outside the partition never reach it.
#[test]
fn hw_device_dispatch() {
    let mut m = machine(vec![0; 2 << 20], 0).unwrap();
    let (files, bd) = fake_ata(&mut m);
    // SAFETY: the machine is set up; the buffers hold the blocks named.
    unsafe {
        let dv = let2drv(&m.cx, b'C').unwrap();
        assert_eq!(
            ((*dv).bd, (*dv).drv_offset, (*dv).size),
            (bd, START as i64, 4096)
        );
        let (name, data) = files.iter().find(|(n, _)| n.ends_with(".HC")).unwrap();
        assert_eq!(
            m.read(&format!("C:{name}")).unwrap().as_deref(),
            Some(&data[..])
        );
        FAKE.with_borrow_mut(|f| f.ops.clear());

        let mut b = [0u8; 1024];
        assert_eq!(
            blk_read(&m.cx, dv, b.as_mut_ptr(), START as i64, 2),
            Ok(true)
        );
        let at = START as usize * 512;
        assert!(FAKE.with_borrow(|f| b[..] == f.disk[at..at + 1024]));
        let w = [0x5Au8; 512];
        let last = END as i64;
        assert_eq!(blk_write(&m.cx, dv, w.as_ptr(), last, 1), Ok(true));
        FAKE.with_borrow(|f| {
            assert_eq!(
                f.ops,
                [
                    (Op::Read, START as i64, 2),
                    (Op::Write, last, 1),
                    (Op::Flush, 0, 0)
                ]
            );
            assert!(
                f.disk[last as usize * 512..][..512]
                    .iter()
                    .all(|&x| x == 0x5A)
            );
        });

        // Outside the partition: refused before the device sees it.
        FAKE.with_borrow_mut(|f| f.ops.clear());
        assert_eq!(
            blk_read(&m.cx, dv, b.as_mut_ptr(), START as i64 - 1, 1),
            Err(Throw::Drv)
        );
        assert_eq!(
            blk_write(&m.cx, dv, w.as_ptr(), last + 1, 1),
            Err(Throw::Drv)
        );
        assert_eq!(blk_read(&m.cx, dv, b.as_mut_ptr(), -1, 1), Err(Throw::Drv));
        assert!(FAKE.with_borrow(|f| f.ops.is_empty()));

        // A device error: the read fails; a failed write is never flushed.
        FAKE.with_borrow_mut(|f| f.fail = Some(Throw::BlkDev));
        assert_eq!(
            blk_read(&m.cx, dv, b.as_mut_ptr(), START as i64, 1),
            Err(Throw::BlkDev)
        );
        assert_eq!(
            blk_write(&m.cx, dv, w.as_ptr(), last, 1),
            Err(Throw::BlkDev)
        );
        FAKE.with_borrow(|f| {
            assert_eq!(f.ops, [(Op::Read, START as i64, 1), (Op::Write, last, 1)]);
        });

        // Without a driver, a `BDT_ATA` device is refused.
        m.cx.hw = None;
        assert_eq!(
            blk_read(&m.cx, dv, b.as_mut_ptr(), START as i64, 1),
            Err(Throw::BlkDev)
        );
    }
}

/// The block contract's errors as exceptions (P7-Block-Readiness.md, "Errors").
#[test]
fn blk_error_throws() {
    use klib::blk::Error;
    assert_eq!(Throw::from(Error::OutOfRange), Throw::Drv);
    for e in [
        Error::ReadOnly,
        Error::Unsupported,
        Error::Io,
        Error::NoMemory,
    ] {
        assert_eq!(Throw::from(e), Throw::BlkDev);
    }
}

/// PR165-F5: a RAM device's first drive is mounted on B because slot A holds another
/// device's bound. The search for its second drive then starts at C, an ATA letter. That
/// partition is not mounted instead of being mounted on a letter of another type, and the
/// first drive stays (#437).
#[test]
fn gpt_second_partition_keeps_its_type() {
    use klib::blk::{Dev, drives, read_mem};
    let (_, mut first) = gpt_redsea_disk();
    let (_, mut disk) = gpt_redsea_disk();
    // A second, empty RedSea file system formatted in place at blocks 1024 to 2047.
    let second = machine(vec![0; 2048 * 512], 1024).unwrap();
    disk[1024 * 512..2048 * 512].copy_from_slice(&second.disk[1024 * 512..]);
    write_gpt(&mut disk, &[(1024, 2047, 0x33), (START, END, 0x22)]);
    let dev = Dev {
        blk_size: 512,
        blocks: BLOCKS,
        read_only: false,
    };
    let ds = drives(&dev, |lba, buf| read_mem(&dev, &disk, lba, buf).is_ok()).unwrap();
    assert_eq!(
        ds.iter().filter(|d| d.fs == klib::blk::Fs::RedSea).count(),
        2
    );
    let m = machine(vec![0; 2 << 20], 0).unwrap();
    // SAFETY: the machine is set up; both disks outlive their devices.
    unsafe {
        // Drive A of another device, freed with its bound kept; the boot drive B freed.
        let (_, n) = gpt_device(&m, &mut first);
        assert_eq!(n, 1);
        (*let2drv(&m.cx, b'A').unwrap()).dv_signature = 0;
        (*m.dv).dv_signature = 0;
        let bd = blk_dev_next_free_slot(&m.cx, b'A', BDT_RAM).unwrap();
        (*bd).RAM_dsk = disk.as_mut_ptr();
        (*bd).max_blk = BLOCKS as i64 - 1;
        (*bd).bd_signature = BD_SIGNATURE_VAL as u32;
        assert_eq!(gpt_drvs_add(&m.cx, bd, &ds), Ok(1));
        assert_eq!({ (*let2drv(&m.cx, b'B').unwrap()).bd }, bd);
        assert!(let2drv(&m.cx, b'C').is_err());
    }
}

/// PR167-F1: after `BlkDevDel`, a new `BDT_ATA` device in the same slot, with a drive
/// HolyC code builds over the whole disk, has no bound. It is refused with `'Drv'` before
/// the hardware sees the request, so block 0 cannot be written.
#[test]
fn hw_replacement_device_is_refused() {
    let mut m = machine(vec![0; 2 << 20], 0).unwrap();
    let (_, bd) = fake_ata(&mut m);
    // SAFETY: the machine is set up; the buffer holds one block.
    unsafe {
        assert_eq!(blk_dev_del(&m.cx, bd), Ok(()));
        let bd2 = blk_dev_next_free_slot(&m.cx, b'C', BDT_ATA).unwrap();
        assert_eq!(bd2, bd);
        (*bd2).max_blk = BLOCKS as i64 - 1;
        (*bd2).bd_signature = BD_SIGNATURE_VAL as u32;
        (*bd2).flags |= BDF_INITIALIZED as u32;
        let dv = drv_make_free_slot(&m.cx, b'C').unwrap();
        (*dv).bd = bd2;
        (*dv).size = BLOCKS as i64;
        (*dv).dv_signature = DRV_SIGNATURE_VAL as u32;
        (*dv).fs_type = FSt_REDSEA as u16;
        FAKE.with_borrow_mut(|f| f.ops.clear());
        let w = [0xEEu8; 512];
        let mut b = [0u8; 512];
        assert_eq!(blk_write(&m.cx, dv, w.as_ptr(), 0, 1), Err(Throw::Drv));
        assert_eq!(blk_read(&m.cx, dv, b.as_mut_ptr(), 0, 1), Err(Throw::Drv));
        FAKE.with_borrow(|f| {
            assert!(f.ops.is_empty());
            assert_eq!(f.disk[510..512], [0x55, 0xAA]);
        });
    }
}

/// The installer's empty data volume (`klib::install::Data`) is block for block what
/// `red_sea_fmt` makes at the data partition's offset, and mounts.
#[test]
fn install_data_matches_red_sea_fmt() {
    use klib::install::{BLK, DATA_START, Data, JOURNAL_BLKS, Layout};
    let data_blks = 40_000;
    let disk = vec![0u8; (DATA_START + data_blks) as usize * BLK];
    // `BlkDevInit` formats the blank RAM drive with `RedSeaFmt` (quick).
    let m = machine(disk, DATA_START as i64).unwrap();
    let d = Data::new(
        &Layout::new(DATA_START + data_blks + JOURNAL_BLKS + 33).unwrap(),
        737_017 << 32,
    );
    let mut b = [0u8; BLK];
    for i in 0..d.used() + 2 {
        d.sector(i, &mut b);
        let at = (DATA_START + i) as usize * BLK;
        if i >= d.used() {
            b = [0; BLK];
        }
        assert_eq!(b[..], m.disk[at..at + BLK], "block {i}");
    }
    assert_eq!(m.list("/*", 0).unwrap().len(), 2);
}
