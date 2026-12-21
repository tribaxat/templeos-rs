//! GUI34 supervisor and installed window application. The host supplies the
//! second image's size and CRC. Every launched copy opens a real window.
#![no_std]
#![no_main]
extern crate alloc;

#[path = "../../sdk/tos.rs"]
mod tos;

use tos::*;

fn install(name: &[u8], size: &[u8], crc: &[u8], version: u8, hint: &[u8]) -> bool {
    let art: &[u8] = match hint {
        b"editor" => include_bytes!("../../../desktop/src/win/Edit.raw"),
        b"folder" => include_bytes!("../../../desktop/src/win/Files.raw"),
        b"terminal" => include_bytes!("../../../desktop/src/win/Term.raw"),
        b"cut" => &[42; 12],
        _ => &[],
    };
    let hint = if art.is_empty() {
        hint
    } else {
        b"icon=Icon.RAW\n"
    };
    let m = [
        b"name=",
        name,
        b"\nabi=1\nversion=",
        &[version],
        b"\nsize=",
        size,
        b"\ncrc=",
        crc,
        b"\n",
        hint,
    ]
    .concat();
    if !matches!(project_create(name), 0 | E_EXIST) {
        return false;
    }
    if !art.is_empty() {
        let Ok(h) = open(&[name, b"/Icon.RAW"].concat(), OPEN_WRITE) else {
            return false;
        };
        let n = write(h, art);
        if close(h) != 0 || n != art.len() as i64 {
            return false;
        }
    }
    let Ok(h) = open(&[name, b"/App.TXT"].concat(), OPEN_WRITE) else {
        return false;
    };
    let n = write(h, &m);
    close(h) == 0 && n == m.len() as i64 && app_install(name, 1) == 0
}

fn export(to: &[u8]) -> bool {
    sc(
        52,
        b"Edit".as_ptr() as u64,
        4,
        to.as_ptr() as u64,
        to.len() as u64,
    ) > 0
}

fn same_export(first: &[u8], second: &[u8]) -> bool {
    let Ok(a) = read_file(first, 4 << 20) else {
        return false;
    };
    read_file(second, 4 << 20).is_ok_and(|b| a == b)
}

fn supervisor(w: u64, size: &[u8], crc: &[u8]) -> bool {
    for (name, hint) in [
        (&b"Edit"[..], &b"editor"[..]),
        (b"Legacy", b""),
        (b"Broken", b"icon=Files:99\n"),
        (b"Cut", b"cut"),
        (b"Files", b"folder"),
        (b"Term", b"terminal"),
    ] {
        if !install(name, size, crc, b'1', hint) {
            return false;
        }
    }
    if !export(b"Edit/one.XFILE") {
        return false;
    }
    debug(b"gui34 ready");
    loop {
        let mut entry = [0; ENTRY_MAX];
        let n = shell_poll(&mut entry);
        if n > 0 {
            let name = &entry[..n as usize];
            let mut out = [0; 4];
            if app_spawn(name, 0, &mut out) != 0 {
                return false;
            }
            for &h in &out[..3] {
                close(h);
            }
            debug(&[&b"gui34 launch "[..], name].concat());
        }
        while let Ok(Some(ev)) = window_event(w) {
            if ev[0] == EV_KEY && ev[2] == 0 {
                let (version, hint) = match ev[1] {
                    114 => (b'2', &b"folder"[..]),
                    110 => (b'3', &b""[..]),
                    113 => {
                        // Restore the icon, remove the actual app and reinstall the older export.
                        return sc(51, b"Edit".as_ptr() as u64, 4, 0, 0) == 2
                            && export(b"Edit/rollback.XFILE")
                            && same_export(b"Edit/two.XFILE", b"Edit/rollback.XFILE")
                            && app_remove(b"Edit") == 0
                            && app_install(b"Edit/one.XFILE", 1 << 62) == 0
                            && export(b"Edit/reinstall.XFILE")
                            && same_export(b"Edit/one.XFILE", b"Edit/reinstall.XFILE");
                    }
                    _ => continue,
                };
                if !install(b"Edit", size, crc, version, hint) {
                    return false;
                }
                if version == b'2' && !export(b"Edit/two.XFILE") {
                    return false;
                }
                debug(&[&b"gui34 version "[..], &[version]].concat());
            }
        }
        yield_now();
    }
}

fn sources() -> bool {
    let package = 1 << 62;
    // The wrong source has the right count. Dedicated art cannot satisfy the record.
    if app_install(b"Import/wrong.XFILE", package) != E_INVAL {
        return false;
    }
    if app_install(b"Import/source.XFILE", package) != 0 {
        return false;
    }
    if !export(b"Edit/source.XFILE") || !same_export(b"Import/source.XFILE", b"Edit/source.XFILE") {
        return false;
    }
    // Restore from the actual imported checkpoint and check both source files.
    if restore(b"Import", 1) != 0 || !same_export(b"Import/Icon.RAW", b"Edit/Icon.RAW") {
        return false;
    }
    // The staging directory has artwork, the selected package has none.
    if app_install(b"Edit/missing.XFILE", package) != 0
        || !export(b"Edit/missing-out.XFILE")
        || !same_export(b"Edit/missing.XFILE", b"Edit/missing-out.XFILE")
    {
        return false;
    }
    sc(51, b"Edit".as_ptr() as u64, 4, 0, 0) == 3
        && export(b"Edit/again.XFILE")
        && same_export(b"Edit/source.XFILE", b"Edit/again.XFILE")
}

// Only the fixed Session.ELF fixture has a Guard file and an AgentPanel
// image. Submit the exact staged record through the product approval path.
fn guarded(mode: &[u8]) -> bool {
    let Ok(record) = read_file(b"Import/Build.REC", 8192) else {
        return false;
    };
    let request = [&b"Import\0"[..], &record].concat();
    let result = sc(
        19,
        request.as_ptr() as u64,
        request.len() as u64,
        0,
        u64::MAX,
    );
    debug(alloc::format!("gui34 guarded result {result}").as_bytes());
    if mode == b"guardshort" {
        result == E_LIMIT && restore(b"Import", 1022) == E_NOENT
    } else {
        result == 0
            && export(b"Edit/guard.XFILE")
            && same_export(b"Edit/guard.XFILE", b"Edit/reference.XFILE")
    }
}

fn main() -> u32 {
    let mut argv = args();
    let params = (argv.next(), argv.next(), argv.next());
    if params.0 == Some(b"swap") {
        debug(b"gui34 cutting rollback");
        sc(51, b"Edit".as_ptr() as u64, 4, 0, 0);
        debug(b"gui34 fail");
        return 1;
    }
    if params.0 == Some(b"cut") {
        debug(b"gui34 cutting install");
        app_install(b"Edit/two.XFILE", 1 << 62);
        debug(b"gui34 fail");
        return 1;
    }
    // Keep Edit's title visible behind the supervisor during live updates.
    let (width, height) = if params.2.is_some() {
        (200, 40)
    } else {
        (440, 220)
    };
    let Ok(w) = window_create(width, height) else {
        return 1;
    };
    if let (Some(_), Some(size), Some(crc)) = params {
        window_title(w, b"Icon catalogue");
        let ok = if params.0 == Some(b"swapshort") {
            sc(51, b"Edit".as_ptr() as u64, 4, 0, 0) == E_LIMIT
        } else if params.0 == Some(b"growshort") {
            app_install(b"Import/source.XFILE", 1 << 62) == E_LIMIT
                && restore(b"Import", 1022) == E_NOENT
        } else if params.0 == Some(b"sharedshort") {
            app_install(b"Import/source.XFILE", 1 << 62) == E_LIMIT
                && restore(b"Import", 1) == E_NOENT
        } else if params.0 == Some(b"appshort") {
            app_install(b"Import/source.XFILE", 1 << 62) == E_LIMIT
                && restore(b"Import", 1) == E_NOENT
                && app_install(b"Edit/missing.XFILE", 1 << 62) == E_LIMIT
        } else if matches!(params.0, Some(b"grow" | b"appgrow" | b"shared")) {
            app_install(b"Import/source.XFILE", 1 << 62) == 0
                && export(b"Edit/grown.XFILE")
                && same_export(b"Edit/grown.XFILE", b"Import/source.XFILE")
        } else if matches!(params.0, Some(b"growcut" | b"growdata")) {
            debug(b"gui34 cutting checkpoint");
            app_install(b"Import/source.XFILE", 1 << 62);
            false
        } else if params.0 == Some(b"growreplay") {
            restore(b"Import", 1022) == 0
                && same_export(b"Import/Icon.RAW", b"Edit/Icon.RAW")
                && same_export(b"Import/App.ELF", b"Edit/reference")
        } else if params.0 == Some(b"sources") {
            sources()
        } else if matches!(
            params.0,
            Some(b"recover" | b"published" | b"short" | b"before" | b"after")
        ) {
            let expected: &[u8] = if matches!(params.0, Some(b"published" | b"before")) {
                b"Edit/two.XFILE"
            } else {
                b"Edit/one.XFILE"
            };
            let mut out = [0; 4];
            (params.0 != Some(b"short")
                || (app_install(b"Edit/two.XFILE", 1 << 62) == E_LIMIT
                    && app_install(b"Import/source.XFILE", 1 << 62) == E_LIMIT
                    && restore(b"Import", 1) == E_NOENT))
                && export(b"Edit/recover.XFILE")
                && same_export(expected, b"Edit/recover.XFILE")
                && app_spawn(b"Edit", 0, &mut out) == 0
        } else {
            supervisor(w, size, crc)
        };
        debug(if ok { b"gui34 pass" } else { b"gui34 fail" });
        debug(b"gui34 done");
        debug(b"screen");
    } else {
        if let Ok(mode) = read_file(b"Edit/Guard", 32) {
            let ok = guarded(&mode);
            debug(if ok { b"gui34 pass" } else { b"gui34 fail" });
            debug(b"gui34 done");
            debug(b"screen");
        } else {
            debug(b"gui34 running");
        }
    }
    loop {
        yield_now();
    }
}
