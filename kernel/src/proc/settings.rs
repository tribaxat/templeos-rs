//! The settings store's calls (GUI28, #379, docs/AD12-Shell.md#settings-store-gui28): any
//! process reads a known setting, and the supervisor or a process it granted
//! `procs::GRANT_SETTINGS` writes one. The rule is `klib::settings`; the file is on drive C
//! outside every workspace, so a confined process reaches it only through these calls.
use super::{copy_in, copy_out, cur, disk, read_file, state, workspace, writable};
use crate::log;
use alloc::vec::Vec;
use klib::dsk;
use klib::settings::{self, Error, FILE_MAX, KEY_MAX, PATH, VALUE_MAX};
use klib::sys::*;

/// The file as the rule reads it: a missing or oversized one is empty.
fn file() -> Result<Vec<u8>, i64> {
    match read_file(PATH, FILE_MAX) {
        Err(E_NOENT | E_LIMIT) => Ok(Vec::new()),
        r => r,
    }
}

/// The `len` bytes at `ptr`, at most `max` and at least one.
fn bytes_in(ptr: u64, len: u64, max: usize, min: u64) -> Result<Vec<u8>, i64> {
    if !(min..=max as u64).contains(&len) {
        return Err(E_INVAL);
    }
    let mut b = alloc::vec![0; len as usize];
    copy_in(ptr, &mut b)?;
    Ok(b)
}

fn refused(e: Error) -> i64 {
    match e {
        Error::Key | Error::Value => E_INVAL,
        Error::Limit => E_LIMIT,
    }
}

/// `settings_read(key, klen, buf, cap)` (call 56): the value of the known setting `key`, or its
/// default when the file has none it accepts, copied to `buf`; its length. Every process may
/// read. `E_INVAL` for a key length outside 1 to `KEY_MAX` or a key the store does not know,
/// `E_LIMIT` when `cap` is below the value's length (nothing copied), `E_FAULT` for memory
/// the process cannot read or write. A drive C that cannot be read gives the defaults, as at
/// start-up.
pub fn read(key: u64, klen: u64, buf: u64, cap: u64) -> Result<i64, i64> {
    let key = bytes_in(key, klen, KEY_MAX, 1)?;
    let file = file().unwrap_or_default();
    let value = settings::read(&file, &key).map_err(refused)?;
    if cap < value.len() as u64 {
        return Err(E_LIMIT);
    }
    writable(state(), buf, value.len() as u64)?;
    copy_out(buf, value)?;
    Ok(value.len() as i64)
}

/// `settings_write(key, klen, value, vlen)` (call 57): sets the known setting `key` to `value`
/// and rewrites the file, in one journal transaction where drive C has a journal, then applies
/// the desk's own values and queues `Event::Settings` to every window; 0. The value the key
/// already reads as, its default included, writes and announces nothing. `E_RIGHTS` unless the caller is the supervisor or was granted
/// `GRANT_SETTINGS`, and always while confined, before any argument is read; `E_INVAL` for a
/// length out of range, an unknown key or a value its rule refuses; `E_LIMIT` when the file
/// would pass `FILE_MAX`; `E_FAULT` for unreadable memory; `E_IO` when drive C cannot be read
/// or written, with the file unchanged.
pub fn write(key: u64, klen: u64, value: u64, vlen: u64) -> Result<i64, i64> {
    let me = cur(state());
    if !me.may_settings || me.confine.is_some() {
        return Err(E_RIGHTS);
    }
    let pid = me.pid;
    let key = bytes_in(key, klen, KEY_MAX, 1)?;
    let value = bytes_in(value, vlen, VALUE_MAX, 0)?;
    let old = file()?;
    let new = settings::set(&old, &key, &value).map_err(refused)?;
    if settings::read(&old, &key) == Ok(&value[..]) {
        return Ok(0);
    }
    // SAFETY: `disk`'s context; `new` is kernel memory.
    disk(|cx| unsafe {
        let bd = dsk::drv_is_writable(cx, b'C')?;
        let blocks = workspace::blocks(new.len()) + 16; // the directory and the bitmap
        workspace::room(cx, blocks)?;
        // A disk without a journal writes through, as the file service does there.
        if crate::journal::journaled(bd) && !crate::journal::begin_install(bd, blocks as usize) {
            return Err(dsk::Throw::Drv);
        }
        workspace::mkdirs(cx, b"C:/Modern/")?;
        if dsk::file_write(cx, PATH, &new, 0, 0)? <= 0 {
            return Err(dsk::Throw::File);
        }
        Ok(())
    })?;
    log!(
        "settings: proc {pid} set {}",
        core::str::from_utf8(&key).unwrap_or("?")
    );
    super::window::settings_changed(&new);
    Ok(0)
}
