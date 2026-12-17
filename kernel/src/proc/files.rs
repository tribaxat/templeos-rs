//! The file calls on drive C and the diagnostic record (AD7).
use super::*;

/// Closes a handle. Closing a file opened to write replaces the file on drive C with what was
/// written, as one journal transaction; `E_IO` when that fails, `E_EXIST` when the path became
/// a directory since the open (the handle is closed anyway).
pub(super) fn handle_close(h: u64) -> Result<i64, i64> {
    let k = state();
    let e = cur(k).handles.close(h)?;
    if e.kind == Kind::File && e.rights & handle::WRITE != 0 {
        let Some(f) = k.files[e.obj as usize].take() else {
            return Ok(0); // a held handle keeps its file; never here
        };
        let confined = cur(k).confine.is_some();
        // SAFETY: `disk`'s context; the slice is kernel memory.
        disk(|cx| unsafe {
            if let Err(e) = workspace::writable_in(cx, &f.path)? {
                return Ok(Err(e));
            }
            // A drive too full fails before the journal holds anything (`workspace::room`).
            let mut need = workspace::blocks(f.data.len());
            if confined {
                // The reserve stays one free run for everyone else (AD16, I77), also after
                // the project's directory moves to a run one block longer (`dir_grow`).
                let dir = &f.path[..f.path.iter().rposition(|&c| c == b'/').unwrap_or(0)];
                need += workspace::RESERVE + workspace::dir_blocks(cx, dir)? + 1;
            }
            workspace::room(cx, need)?;
            match dsk::file_write(cx, &f.path, &f.data, 0, 0)? {
                0 => Err(dsk::Throw::File), // the write failed; -1 is an empty file
                _ => Ok(Ok(())),
            }
        })??;
        return Ok(0);
    }
    release(k, e);
    Ok(0)
}

/// Runs a `klib::dsk` operation for the file service under the disk lock, in Adam's context
/// (no task is current in the modern profile), and commits what it wrote to a journaled drive
/// as one transaction (I59). A failed operation commits nothing: what it wrote is discarded
/// and the drive becomes read-only for the boot (`journal::abandon`), so the file stays as it
/// was. `E_IO` on any failure. It runs on the load stack: making a directory, as AD8's calls
/// do, nests `klib::dsk` deeper than a process's 16 KiB kernel stack holds in a debug build.
pub(super) fn disk<T>(f: impl FnOnce(&dsk::Ctx) -> Result<T, dsk::Throw>) -> Result<T, i64> {
    let mut r = Err(E_IO);
    let top = state().load_top;
    // SAFETY: the load stack is heap memory used by nothing else, and one load or disk call
    // runs at a time: neither switches processes, neither runs the other, and the interrupts
    // a call takes (I107) only push a frame below it.
    unsafe { ring3::call_on(top, || r = disk_on(f)) };
    r
}

/// `disk` on the stack it is called on, for a caller already on the load stack (the loader
/// reading an image file, `ImageFile`).
pub(super) fn disk_on<T>(f: impl FnOnce(&dsk::Ctx) -> Result<T, dsk::Throw>) -> Result<T, i64> {
    let cx = crate::ramdisk::cx_for(crate::task::adam());
    let on = x86_64::instructions::interrupts::are_enabled();
    crate::api::dsk::locked(|| {
        // The lock masks interrupts for the compatibility profile's task switches. A call keeps
        // taking PS/2 input (GUI12, I107), which touches neither the disk nor the lock; at boot,
        // before the first process, they stay off.
        if on {
            x86_64::instructions::interrupts::enable();
        }
        let r = match f(&cx) {
            Ok(v) => crate::journal::commit().map(|()| v).map_err(|_| E_IO),
            Err(_) => {
                crate::journal::abandon();
                Err(E_IO)
            }
        };
        x86_64::instructions::interrupts::disable();
        r
    })
}

/// Where the file at `path` lies on drive C (`dsk::file_read_at`, nothing read): exactly that
/// name, a file; `E_NOENT` when there is none.
pub(super) fn file_run(path: &[u8]) -> Result<dsk::Run, i64> {
    // SAFETY: `disk`'s context.
    disk(|cx| unsafe { dsk::file_read_at(cx, path, 0, &mut []) })?.ok_or(E_NOENT)
}

/// Opens the file `name` (`len` bytes) of the service's directory to read (`OPEN_READ`, a
/// file of any size, of which nothing is read yet) or to write (`OPEN_WRITE`, an empty
/// content), or the file of the read-only SDK volume at that path (`OPEN_SDK`, T6), and writes
/// the handle to `out`. Every check comes before anything is made.
pub(super) fn file_open(ptr: u64, len: u64, mode: u64, out: u64) -> Result<i64, i64> {
    let (write, sdk) = match mode {
        OPEN_READ => (false, false),
        OPEN_WRITE => (true, false),
        OPEN_SDK => (false, true),
        _ => return Err(E_INVAL),
    };
    if len
        > if sdk {
            klib::sdk::PATH_MAX
        } else {
            app::PATH_MAX
        } as u64
    {
        return Err(E_INVAL);
    }
    const _: () = assert!(app::PATH_MAX <= klib::sdk::PATH_MAX);
    let mut buf = [0u8; klib::sdk::PATH_MAX];
    let name = &mut buf[..len as usize];
    copy_in(ptr, name)?;
    if sdk {
        // The volume is read-only and holds no project, so confinement does not reach it.
        if !klib::sdk::path_ok(name) {
            return Err(E_INVAL);
        }
    } else {
        app::path(name)?;
        allowed(name, write)?;
    }
    let k = state();
    writable(k, out, 8)?;
    let slot = k.files.iter().position(Option::is_none).ok_or(E_LIMIT)?;
    if cur(k).handles.free() == 0 {
        return Err(E_LIMIT);
    }
    let path = if !sdk {
        [FILES_DIR, name].concat()
    } else if crate::nvme::sdk_mounted() {
        [&[crate::nvme::SDK_LET, b':', b'/'], &name[..]].concat()
    } else {
        return Err(E_IO); // no drive `L`, which `klib::dsk` would fail on
    };
    if write {
        workspace::writable_path(&path)?;
    }
    let run = if write { None } else { Some(file_run(&path)?) };
    let rights = if write { handle::WRITE } else { handle::READ };
    let e = Entry {
        kind: Kind::File,
        rights,
        obj: slot as u32,
    };
    let h = cur(k).handles.insert(e)?; // a slot is free
    k.files[slot] = Some(File {
        path,
        data: Vec::new(),
        run,
        pos: 0,
    });
    copy_out(out, &h.to_le_bytes())?;
    Ok(0)
}

/// The whole file at `path` on drive C: exactly that name, no `.Z` twin and no directory
/// above (`file_read_exact`), at most `max` bytes, refused by its directory entry before
/// anything is allocated. Its bytes are as stored: `klib::dsk` takes compression from the name
/// alone (`file_attr`), and `app::name` refuses every `.Z` name.
pub(super) fn read_file(path: &[u8], max: usize) -> Result<Vec<u8>, i64> {
    // SAFETY: `disk`'s context, with drive C mounted at boot or absent, which `klib::dsk`
    // refuses.
    disk(|cx| unsafe { read_exact(cx, path, max) })?
}

/// `read_file` inside `disk`: at most `max` bytes.
///
/// # Safety
/// `cx` is `disk`'s context.
pub(super) unsafe fn read_exact(
    cx: &dsk::Ctx,
    path: &[u8],
    max: usize,
) -> Result<Result<Vec<u8>, i64>, dsk::Throw> {
    // SAFETY: the caller's.
    let (p, size, _) = unsafe { dsk::file_read_exact(cx, path, max as i64) }?;
    if p.is_null() {
        return Ok(Err(if size > max as i64 { E_LIMIT } else { E_NOENT }));
    }
    let mut data = Vec::new();
    let fits = (0..=max as i64).contains(&size);
    let r = if !fits || data.try_reserve_exact(size as usize).is_err() {
        Err(E_LIMIT)
    } else {
        // SAFETY: the allocation holds `size` bytes.
        data.extend_from_slice(unsafe { core::slice::from_raw_parts(p, size as usize) });
        Ok(data)
    };
    crate::mem::free(p);
    Ok(r)
}

/// Copies up to `cap` bytes from the read position of the file `h` names to `ptr` and
/// advances it; 0 at the end. As `read_at`.
pub(super) fn file_read(h: u64, ptr: u64, cap: u64) -> Result<i64, i64> {
    let k = state();
    let f = cur(k).handles.get(h, Kind::File, handle::READ)?.obj as usize;
    let pos = k.files[f].as_ref().ok_or(E_BADHANDLE)?.pos;
    let n = read_at(f, pos, ptr, cap)?;
    if let Some(file) = state().files[f].as_mut() {
        file.pos += n as u64;
    }
    Ok(n)
}

/// `file_read_at(h, off, ptr, cap)` (X1): as `file_read` at `off`, the position unchanged.
pub(super) fn file_read_at(h: u64, off: u64, ptr: u64, cap: u64) -> Result<i64, i64> {
    let f = cur(state()).handles.get(h, Kind::File, handle::READ)?.obj as usize;
    read_at(f, off, ptr, cap)
}

/// Copies up to `cap` bytes, at most `READ_MAX`, at `off` of the open file `f` to `ptr`; 0 at
/// or past the end. Only the blocks of those bytes are read, through a buffer of their size.
/// `E_IO` when the file was replaced, removed or renamed since the open: its old blocks may
/// belong to another file by now.
pub(super) fn read_at(f: usize, off: u64, ptr: u64, cap: u64) -> Result<i64, i64> {
    let k = state();
    // A read handle keeps its file, which has a run.
    let file = k.files[f].as_ref().ok_or(E_BADHANDLE)?;
    let (run, path) = (file.run.ok_or(E_BADHANDLE)?, file.path.clone());
    let n = (run.size as u64)
        .saturating_sub(off)
        .min(cap)
        .min(READ_MAX as u64) as usize;
    writable(k, ptr, n as u64)?;
    if n == 0 {
        return Ok(0);
    }
    let mut buf = Vec::new();
    buf.try_reserve_exact(n).map_err(|_| E_LIMIT)?;
    buf.resize(n, 0);
    // SAFETY: `disk`'s context; the buffer is kernel memory.
    let now = disk(|cx| unsafe { dsk::file_read_at(cx, &path, off, &mut buf) })?;
    if now != Some(run) {
        log!("file service: a file changed while open to read");
        return Err(E_IO);
    }
    copy_out(ptr, &buf)?;
    Ok(n as i64)
}

/// Appends `len` bytes at `ptr` to the file `h` names; `E_LIMIT`, appending nothing, past
/// `FILE_MAX` bytes.
pub(super) fn file_write(h: u64, ptr: u64, len: u64) -> Result<i64, i64> {
    let k = state();
    let f = cur(k).handles.get(h, Kind::File, handle::WRITE)?.obj as usize;
    uaccess::check(ptr, len)?;
    let held: usize = k.files.iter().flatten().map(|f| f.data.capacity()).sum();
    let Some(file) = k.files[f].as_mut() else {
        return Err(E_BADHANDLE);
    };
    let old = file.data.len();
    if len > (FILE_MAX - old) as u64 {
        return Err(E_LIMIT);
    }
    // Doubling, as `try_reserve` would, but never past `FILE_MAX`, so appends are not each a
    // reallocation, and never past `WRITE_MAX` for all buffers.
    let want = (2 * old).clamp(old + len as usize, FILE_MAX);
    if held - file.data.capacity() + want > WRITE_MAX {
        return Err(E_LIMIT);
    }
    file.data
        .try_reserve_exact(want - old)
        .map_err(|_| E_LIMIT)?;
    file.data.resize(old + len as usize, 0);
    if let Err(e) = copy_in(ptr, &mut file.data[old..]) {
        file.data.truncate(old);
        return Err(e);
    }
    Ok(len as i64)
}

/// Reports a diagnostic record (`klib::app::diag`) as the AD2 event `diagnostic <level>
/// app.source "proc <pid> <file>:<line>:<column>: <text>"` and the same log line.
pub(super) fn diagnose(ptr: u64, len: u64) -> Result<i64, i64> {
    const MAX: usize = app::DIAG_HEADER + app::DIAG_FILE_MAX + app::DIAG_TEXT_MAX;
    if len > MAX as u64 {
        return Err(E_INVAL);
    }
    let mut buf = [0u8; MAX];
    let rec = &mut buf[..len as usize];
    copy_in(ptr, rec)?;
    let d = app::diag(rec)?;
    let p = cur(state());
    // One slot past the bound is kept for an error, so a panic's report still arrives.
    if p.diags >= DIAGS + u32::from(d.level == "error") {
        return Err(E_LIMIT);
    }
    p.diags += 1;
    let msg = d.message(p.pid);
    note(p.pid, syslog::DIAG, &p.name, &msg);
    serial::event("diagnostic", &[d.level, "app.source", &msg]);
    Ok(0)
}
