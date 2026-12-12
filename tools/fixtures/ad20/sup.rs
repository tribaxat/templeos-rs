//! The session supervisor of AD20's product scenario (#65, `test_ad20_product.py`). Arguments:
//! `<agent size> <crc> <panel size> <crc> <wasi size> <crc> <build size> <crc> <broken size>
//! <crc>`, images 1 to 5 of `/Modern/Run.TXT`. One image serves every boot of the scenario: the
//! stage is the top-level file `Stage.TXT` of drive C, absent on a fresh drive, and the supervisor
//! writes the next stage's name there when its own ends, so a slot rollback (AD19) returns the
//! same supervisor and drive C says where the scenario is.
//!
//! - `create`: installs `Agent`, `AgentPanel`, `wasi` and `build` (no build adapter: the
//!   scenario has no build host), makes the workspace `Find` (the SDK and `notes.txt`); after one
//!   panel session and one launch of `Find` from the launcher, exports `Find` as `Find.XFILE`.
//! - `reboot`: one launch of `Find` from the launcher, then one panel session; then the user's
//!   side of a bad update: `app_previous` returns `Find` to the version before, `restore` returns
//!   the workspace to that version's revision, and `Find needle` runs confined in it.
//! - `fault`: logs the boot slots (the boot after AD19's rollback), installs image 5 as `App`
//!   from the workspace `Fix` (AD25's `broken.rs`), runs it once, so it faults; one panel session.
//! - `offline`: two panel sessions and one launch of `Find` from the launcher between them.
//!
//! Every stage serves the launcher as `ui_sup.rs` does, and answers the panel's `install?
//! <project>` with `app_install` (a local build: no `Build.SIG`, no check).
#![no_std]
#![no_main]
extern crate alloc;

#[path = "../../sdk/tos.rs"]
mod tos;

use alloc::format;
use alloc::vec::Vec;
use tos::*;

const SDK: &[u8] = include_bytes!("../../sdk/tos.rs");
const PANEL: &[u8] = b"AgentPanel";
const NOTES: &[u8] = b"Notes of the Find workspace.\nthe needle is here\n";

fn put(name: &[u8], data: &[u8]) -> bool {
    let Ok(h) = open(name, OPEN_WRITE) else {
        return false;
    };
    let w = write(h, data);
    close(h) == 0 && w == data.len() as i64
}

fn install(name: &[u8], index: u64, size: &[u8], crc: &[u8], extra: &[u8]) -> i64 {
    let m = [
        b"name=",
        name,
        b"\nabi=1\nversion=1\nsize=",
        size,
        b"\ncrc=",
        crc,
        b"\n",
        extra,
    ]
    .concat();
    if !put(b"Pkg/App.TXT", &m) {
        return -1;
    }
    app_install(b"Pkg", index)
}

/// Starts an installed application with streams, in `dir` with `flags`.
fn start(args: &[&[u8]], dir: &[u8], flags: u64) -> Option<[u64; 4]> {
    let mut r = (args.len() as u32).to_le_bytes().to_vec();
    for a in args {
        r.extend_from_slice(a);
        r.push(0);
    }
    r.extend_from_slice(dir);
    r.push(0);
    let mut h = [0; 4];
    (launch(&r, flags, &mut h) == 0).then_some(h)
}

/// Runs an application to its end, its output logged as `sup <name> said <line>`; its exit status.
fn run(args: &[&[u8]], dir: &[u8], flags: u64) -> Option<i64> {
    let h = start(args, dir, flags)?;
    let mut out = Vec::new();
    let mut m = [0; CHUNK];
    loop {
        let n = recv(h[2], &mut m);
        if n < 0 {
            break;
        }
        out.extend_from_slice(&m[..n as usize]);
    }
    let code = wait(h[0]);
    for x in &h[..3] {
        close(*x);
    }
    for l in out.split(|&c| c == b'\n').filter(|l| !l.is_empty()) {
        debug(&[b"sup ", args[0], b" said ", l].concat());
    }
    Some(code)
}

/// The boot slots (call 38), as AD19's fixture reads them.
fn slots() {
    let mut b = [0u8; STATUS_LEN];
    if boot_slot(SLOT_STATUS, 0, &mut b) != STATUS_LEN as i64 {
        debug(b"sup slots unknown");
        return;
    }
    let s = format!(
        "sup slots booted {} active {} trial {} confirmed {} failed {} reason {}",
        b[512], b[16], b[17], b[19], b[20], b[21]
    );
    debug(s.as_bytes());
}

/// A process the supervisor started from the launcher, with its output in lines.
struct Proc {
    name: Vec<u8>,
    h: [u64; 4],
    out: bool,
    held: Vec<u8>,
}

impl Proc {
    /// Relays what it wrote, without blocking; its exit status once it has ended.
    fn pump(&mut self) -> Option<i64> {
        let mut m = [0; CHUNK];
        while self.out && wait_poll(&[self.h[2]]) == 0 {
            let n = recv(self.h[2], &mut m);
            if n < 0 {
                self.out = false;
                break;
            }
            if self.held.len() > 16 << 10 {
                self.held.clear();
            }
            self.held.extend_from_slice(&m[..n as usize]);
            while let Some(i) = self.held.iter().position(|&b| b == b'\n') {
                let l: Vec<u8> = self.held.drain(..=i).take(i).collect();
                if self.name != PANEL {
                    debug(&[b"sup ", &self.name[..], b" said ", &l].concat());
                } else if let Some(p) = l.strip_prefix(b"install? ") {
                    // A local build leaves no `Build.SIG`: the install alone (docs/AD17-Build.md).
                    let r = app_install(p, 0);
                    debug(format!("sup install {r}").as_bytes());
                    send(self.h[1], format!("install {r}\n").as_bytes());
                } else {
                    debug(&l);
                }
            }
        }
        if self.out || wait_poll(&[self.h[0]]) != 0 {
            return None;
        }
        let code = wait(self.h[0]);
        for x in &self.h[..3] {
            close(*x);
        }
        Some(code)
    }
}

/// Serves the launcher until `panels` panel sessions and `finds` launches of `Find` have ended.
fn serve(panels: u32, finds: u32) {
    let mut procs: Vec<Proc> = Vec::new();
    let (mut p, mut f) = (0, 0);
    let mut name = [0u8; 64];
    while !(procs.is_empty() && p >= panels && f >= finds) {
        let n = shell_poll(&mut name);
        if n > 0 {
            let mut name = &name[..n as usize];
            if name == b"Agent" {
                name = PANEL;
            }
            if name == PANEL && procs.iter().any(|p| p.name == PANEL) {
                shell_notice(b"the agent panel is open");
            } else if let Some(h) = start(&[name], b"/", 0) {
                debug(&[b"sup started ", name].concat());
                procs.push(Proc {
                    name: name.to_vec(),
                    h,
                    out: true,
                    held: Vec::new(),
                });
            } else {
                debug(&[b"sup launch failed: ", name].concat());
            }
        }
        let mut i = 0;
        while i < procs.len() {
            let Some(code) = procs[i].pump() else {
                i += 1;
                continue;
            };
            let q = procs.remove(i);
            debug(&[b"sup ", &q.name[..], format!(" exit {code}").as_bytes()].concat());
            p += (q.name == PANEL) as u32;
            f += (q.name == b"Find") as u32;
        }
        yield_now();
    }
}

/// The `revision <n>` line of the installed application's source record.
fn revision(app: &[u8]) -> Option<u64> {
    let mut rec = [0; 256];
    let n = usize::try_from(app_source(app, &mut rec)).ok()?;
    let line = rec[..n]
        .split(|&c| c == b'\n')
        .find_map(|l| l.strip_prefix(b"revision "))?;
    core::str::from_utf8(line).ok()?.parse().ok()
}

fn main() -> u32 {
    let a: Vec<&[u8]> = args().collect();
    let [
        asize,
        acrc,
        psize,
        pcrc,
        wsize,
        wcrc,
        bsize,
        bcrc,
        fsize,
        fcrc,
    ] = a[..]
    else {
        debug(b"sup bad arguments");
        return 2;
    };
    let stage = read_file(b"Stage.TXT", 64).unwrap_or_else(|_| b"create".to_vec());
    let stage = stage.strip_suffix(b"\n").unwrap_or(&stage);
    debug(&[b"sup stage ", stage].concat());
    let next: &[u8] = match stage {
        b"create" => {
            let ok = project_create(b"Pkg") == 0
                && install(b"Agent", 1, asize, acrc, b"") == 0
                && install(PANEL, 2, psize, pcrc, b"") == 0
                && install(b"wasi", 3, wsize, wcrc, b"memory=1024\n") == 0
                && install(b"build", 4, bsize, bcrc, b"") == 0
                && project_create(b"Find") == 0
                && put(b"Find/tos.rs", SDK)
                && put(b"Find/notes.txt", NOTES);
            debug(format!("sup create setup {}", if ok { "ready" } else { "failed" }).as_bytes());
            if !ok {
                return 1;
            }
            debug(b"ready ad20");
            serve(1, 1);
            // AD18's package of the installed application, outside the workspace (D27).
            let r = sc(
                52,
                b"Find".as_ptr() as u64,
                4,
                b"Find.XFILE".as_ptr() as u64,
                10,
            );
            debug(format!("sup export Find {r}").as_bytes());
            b"reboot"
        }
        b"reboot" => {
            debug(b"ready ad20");
            serve(1, 1);
            // The user returns to the version before the bad update, and its sources.
            let v = sc(51, b"Find".as_ptr() as u64, 4, 0, 0);
            let rev = revision(b"Find");
            let r = rev.map_or(-1, |n| restore(b"Find", n));
            debug(format!("sup previous Find {v} revision {rev:?} restore {r}").as_bytes());
            let src = read_file(b"Find/main.rs", 1 << 20).unwrap_or_default();
            let bad = src.windows(11).any(|w| w == b"starts_with");
            debug(format!("sup main.rs {} bytes, bad change {bad}", src.len()).as_bytes());
            let code = run(
                &[b"Find", b"needle"],
                b"/Find",
                LAUNCH_CONFINE | LAUNCH_READ_ONLY,
            );
            debug(format!("sup Find needle exit {code:?}").as_bytes());
            b"fault"
        }
        b"fault" => {
            slots();
            let m = [
                b"name=App\nabi=1\nversion=1\nsize=",
                fsize,
                b"\ncrc=",
                fcrc,
                b"\n",
            ]
            .concat();
            let ok = project_create(b"Fix") == 0
                && put(b"Fix/tos.rs", SDK)
                && put(b"Fix/main.rs", include_bytes!("../ad25/broken.rs"))
                && put(b"Fix/App.TXT", &m)
                && app_install(b"Fix", 5) == 0;
            // The user runs the installed application, which faults.
            let code = run(&[b"App"], b"/", 0);
            debug(
                format!(
                    "sup fault setup {} App exit {code:?}",
                    if ok { "ready" } else { "failed" }
                )
                .as_bytes(),
            );
            if !ok {
                return 1;
            }
            debug(b"ready ad20");
            serve(1, 0);
            b"offline"
        }
        b"offline" => {
            debug(b"ready ad20");
            serve(2, 1);
            b"done"
        }
        _ => {
            debug(b"sup nothing to do");
            return 1;
        }
    };
    let ok = put(b"Stage.TXT", &[next, b"\n"].concat());
    let tail: &[u8] = if ok { b"" } else { b" not stored" };
    debug(&[b"sup stage ", stage, b" done, next ", next, tail].concat());
    if ok { 0 } else { 1 }
}
