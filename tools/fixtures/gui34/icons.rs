//! GUI34 supervisor and installed window application. The host supplies the
//! second image's size and CRC. Every launched copy opens a real window.
#![no_std]
#![no_main]
extern crate alloc;

#[path = "../../sdk/tos.rs"]
mod tos;

use tos::*;

fn install(name: &[u8], size: &[u8], crc: &[u8], version: u8, hint: &[u8]) -> bool {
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
    let Ok(h) = open(&[name, b"/App.TXT"].concat(), OPEN_WRITE) else {
        return false;
    };
    let n = write(h, &m);
    close(h) == 0 && n == m.len() as i64 && app_install(name, 1) == 0
}

fn supervisor(w: u64, size: &[u8], crc: &[u8]) -> bool {
    for (name, hint) in [
        (&b"Edit"[..], &b"icon=Editor\n"[..]),
        (b"Legacy", b""),
        (b"Broken", b"icon=Files:99\n"),
        (b"Cut", b"icon=Term"),
        (b"Files", b"icon=Files\n"),
        (b"Term", b"icon=Terminal\n"),
    ] {
        if !install(name, size, crc, b'1', hint) {
            return false;
        }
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
                    114 => (b'2', &b"icon=Files\n"[..]),
                    110 => (b'3', &b""[..]),
                    113 => return true,
                    _ => continue,
                };
                if !install(b"Edit", size, crc, version, hint) {
                    return false;
                }
                debug(&[&b"gui34 version "[..], &[version]].concat());
            }
        }
        yield_now();
    }
}

fn main() -> u32 {
    let mut argv = args();
    let params = (argv.next(), argv.next(), argv.next());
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
        let ok = supervisor(w, size, crc);
        debug(if ok { b"gui34 pass" } else { b"gui34 fail" });
        debug(b"gui34 done");
        debug(b"screen");
    } else {
        debug(b"gui34 running");
    }
    loop {
        yield_now();
    }
}
