//! The display and settings calls (GUI29).
use super::*;

pub(super) const DISPLAY_PATH: &[u8] = b"C:/Modern/Display.TXT";

/// # Safety
/// The caller holds the drive lock through disk, before any journal writes.
pub(super) unsafe fn mounted_display(
    cx: &dsk::Ctx,
    writing: bool,
) -> Result<Option<desktop::display::Request>, dsk::Throw> {
    // SAFETY: the caller's lock, as for `mounted_file`.
    let file = unsafe { mounted_file(cx, desktop::display::DISPLAY_FILE, writing)? };
    let parse = |(b, n): ([u8; 512], usize)| desktop::display::parse_display(&b[..n]);
    file.map(parse).transpose().map_err(|_| dsk::Throw::Drv)
}

/// `C:/Modern/<file>` as the boot reads it, or with `writing` only the check that a write
/// keeps it readable there (`desktop::display::modern_path`).
///
/// # Safety
/// The caller holds the drive lock through disk, before any journal writes.
unsafe fn mounted_file(
    cx: &dsk::Ctx,
    file: &[u8],
    writing: bool,
) -> Result<Option<([u8; 512], usize)>, dsk::Throw> {
    // SAFETY: let2drv checks the drive and the lock keeps it mounted. Every
    // transfer is one checked block into a private 512-byte buffer.
    unsafe {
        let dv = dsk::let2drv(cx, b'C')?;
        let start = u64::try_from((*dv).drv_offset).map_err(|_| dsk::Throw::Drv)?;
        let end = (*dv)
            .drv_offset
            .checked_add((*dv).size)
            .and_then(|n| u64::try_from(n).ok())
            .ok_or(dsk::Throw::Drv)?;
        let read = |at: u64, b: &mut [u8; 512]| {
            at >= start
                && at < end
                && matches!(
                    dsk::blk_read(cx, dv, b.as_mut_ptr(), at as i64, 1),
                    Ok(true)
                )
        };
        if writing {
            desktop::display::modern_path(file, start, end, true, read)
                .map_err(|_| dsk::Throw::Drv)?;
            Ok(None)
        } else {
            desktop::display::stored_file(file, start, end, read).map_err(|_| dsk::Throw::Drv)
        }
    }
}

pub(super) fn display_text(r: desktop::display::Request) -> String {
    format!("{}x{}@{}\n", r.width, r.height, r.scale)
}

/// Call 56: the line of the setting `key` names (`Settings::read`), the offset line for an
/// empty key (GUI32).
pub(super) fn settings_read(ptr: u64, cap: u64, at: u64, len: u64) -> Result<i64, i64> {
    if len > SETTINGS_MAX as u64 {
        return Err(E_LIMIT);
    }
    let mut buf = [0; SETTINGS_MAX];
    let key = &mut buf[..len as usize];
    copy_in(at, key)?;
    let text = match &*key {
        b"display" => format!(
            "display={}",
            display_text(state().next_display.ok_or(E_NOENT)?)
        )
        .into_bytes(),
        b"display_active" => format!(
            "display_active={}",
            display_text(crate::display::active().ok_or(E_NOENT)?)
        )
        .into_bytes(),
        _ => state().settings.read(key)?,
    };
    if cap < text.len() as u64 {
        return Err(E_LIMIT);
    }
    writable(state(), ptr, text.len() as u64)?;
    copy_out(ptr, &text)?;
    Ok(text.len() as i64)
}

pub(super) fn settings_write(ptr: u64, len: u64) -> Result<i64, i64> {
    let me = cur(state());
    if !me.may_write_settings || me.confine.is_some() {
        return Err(E_RIGHTS);
    }
    if len > SETTINGS_MAX as u64 {
        return Err(E_LIMIT);
    }
    let mut buf = [0; SETTINGS_MAX];
    let line = &mut buf[..len as usize];
    copy_in(ptr, line)?;
    let mut new = state().settings.clone();
    let (path, changed, request) = if let Some(value) = line.strip_prefix(b"display=") {
        let r = desktop::display::parse_display(value).map_err(|_| E_INVAL)?;
        if !value.contains(&b'@') || !crate::display::supported(r) {
            return Err(E_INVAL);
        }
        (DISPLAY_PATH, state().next_display != Some(r), Some(r))
    } else {
        let change = settings::change(line)?;
        let path = match change {
            settings::Change::Theme(_) | settings::Change::Accent(_) => settings::APPEARANCE,
            settings::Change::Offset(_) | settings::Change::Open(..) => settings::PATH,
            settings::Change::Key(..) | settings::Change::KeysDefault => settings::KEYS,
            _ => settings::INPUT,
        };
        (path, new.apply(change)?, None)
    };
    let admitted = state().display_disk;
    let check = |cx: &dsk::Ctx, bd| {
        if request.is_none() {
            return Ok(Ok(()));
        }
        // No controller borrow is live. Check C, BDF, namespace and GPT
        // under this same lock before accepting either a no-op or a write.
        // SAFETY: `save_c`'s locked context, before any journal write.
        unsafe { crate::nvme::display_target(admitted, bd) }?;
        // SAFETY: as above.
        let saved = unsafe { mounted_display(cx, changed) }?;
        Ok(if !changed && saved != request {
            Err(E_IO)
        } else {
            Ok(())
        })
    };
    save_c(path, changed, check, || {
        Ok(if let Some(r) = request {
            display_text(r).into_bytes()
        } else if path == settings::APPEARANCE {
            new.appearance()
        } else if path == settings::KEYS {
            new.encode_keys()
        } else if path == settings::INPUT {
            new.encode_input()?
        } else {
            new.encode()
        })
    })?;
    if changed {
        // `change` admitted only printable ASCII and a line end.
        let line = core::str::from_utf8(line.trim_ascii_end()).unwrap_or("?");
        log!("settings set {line}");
        if request.is_some() {
            state().next_display = request;
        }
        window::apply_settings(&new, true);
        state().settings = new;
    }
    Ok(0)
}

/// In one disk call: `check(cx, bd)` with drive C's writable device `bd` (an `Ok(Err)` refuses),
/// then `bytes()` becomes the file `path` of drive C in one journal transaction. With `changed`
/// clear it only checks that drive C is persistent. Nothing is written when it refuses.
fn save_c(
    path: &[u8],
    changed: bool,
    check: impl FnOnce(&dsk::Ctx, *mut klib::hc::CBlkDev) -> Result<Result<(), i64>, dsk::Throw>,
    bytes: impl FnOnce() -> Result<Vec<u8>, i64>,
) -> Result<(), i64> {
    // SAFETY: disk supplies Adam's locked context. The device stays mounted
    // throughout this call and both path and data are kernel-owned.
    disk(|cx| unsafe {
        use crate::journal::{self, Install};
        let bd = dsk::drv_is_writable(cx, b'C')?;
        if let Err(e) = check(cx, bd)? {
            return Ok(Err(e));
        }
        // Even a no-op requires a persistent drive. The normal disk epilogue
        // releases its empty reservation. RAM C has no journal.
        let required = if changed {
            // FileWrite implicitly creates Modern when missing. Allow for
            // the growing directory, the new file and any new directory.
            let missing = !dsk::is_dir(cx, b"C:/Modern")?;
            let parent: &[u8] = if missing { b"C:/" } else { b"C:/Modern" };
            let blocks = workspace::dir_blocks(cx, parent)?;
            workspace::room(cx, blocks + 2 + i64::from(missing))?;
            // Check the actual target under the disk lock, even if it has
            // changed since boot. An experimental combined file is read-only.
            let mut prefix = [0; b"settings=1\naccent=".len()];
            let old =
                dsk::file_read_at(cx, path, 0, &mut prefix)?.map_or(0, |run| run.size as usize);
            if path == settings::PATH && settings::combined(&prefix) {
                return Ok(Err(E_IO));
            }
            settings::journal_blocks(blocks as usize, old)
        } else {
            0
        };
        if !journal::begin_install(bd, required) {
            return Err(dsk::Throw::Drv);
        }
        if !changed {
            return Ok(Ok(()));
        }
        if dsk::is_dir(cx, path)? {
            return Err(dsk::Throw::File);
        }
        let bytes = match bytes() {
            Ok(b) => b,
            Err(e) => return Ok(Err(e)),
        };
        if dsk::file_write(cx, path, &bytes, 0, 0)? <= 0 {
            return Err(dsk::Throw::File);
        }
        match journal::commit_install(bd, || true)? {
            Install::Published => Ok(Ok(())),
            Install::RecoveryPending => Ok(Err(E_RECOVERY)),
            Install::Expired => Err(dsk::Throw::Drv),
        }
    })?
}

/// Call 64 (GUI20): the supervisor turns the machine off or restarts it. Each disk call commits
/// drive C's journal and flushes the device synchronously before it returns, and none runs
/// during this call, so nothing is pending by construction: the empty disk call only takes the
/// disk lock and checks the journal's state (`E_IO` there is not expected). `POWER_COMPAT` first saves `PROFILE_PATH` on an installed QEMU disk, under the
/// display save's checks (I133): `E_IO` on a live or direct boot. Returns only on failure.
pub(super) fn power(kind: u64) -> Result<i64, i64> {
    let kind = power_kind(kind, supervisor().is_ok())?;
    if kind == POWER_COMPAT {
        let admitted = state().display_disk;
        let check = |cx: &dsk::Ctx, bd| {
            // SAFETY: `save_c`'s locked context, before any journal write.
            unsafe { crate::nvme::display_target(admitted, bd) }?;
            // SAFETY: as above.
            unsafe { mounted_file(cx, desktop::display::PROFILE_FILE, true) }?;
            Ok(Ok(()))
        };
        save_c(
            PROFILE_PATH,
            true,
            check,
            || Ok(b"compatibility\n".to_vec()),
        )?;
        log!("power: C:/Modern/Profile.TXT compatibility");
    }
    disk(|_| Ok(()))?;
    log!("power {kind}: drive C committed");
    if kind != POWER_OFF {
        crate::acpi::reset();
    }
    let Err(why) = crate::acpi::power_off();
    log!("power off failed: {why}");
    Err(E_IO)
}
