//! The supervisor of #622's direct Anthropic checks (docs/AD14-Model.md), in the user's place.
//! Arguments: `<agent size> <agent crc> fixture <good port> <rogue port> <silent port>` or
//! `<agent size> <agent crc> live <model>`; image 1 of `/Modern/Run.TXT` is the agent.
//!
//! It installs the agent as `Agent`, then for each case makes a workspace, writes `Agent.CFG`
//! with a `model dns` line and, for the fixture, the test build's `Hosts.TST`, and drives one
//! agent session through its standard input, logging every line the agent writes. The fixture
//! cases are good (text and a tool call), wrong (a certificate for another name), stale (a first
//! address with an untrusted certificate), refusal, truncated (`max_tokens` after a whole tool
//! call), drop (a cut stream), timeout (a silent service) and cancel (a stalled stream cancelled,
//! then `retry`). `live` runs one turn against api.anthropic.com resolved by guest DNS.
#![no_std]
#![no_main]
extern crate alloc;

#[path = "../../sdk/tos.rs"]
mod tos;

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use tos::*;

enum Act {
    Send(&'static str),
    /// Sends the text after this many seconds of the clock.
    Later(u64, &'static str),
}

fn pause(secs: u64) {
    let end = clock_time().map_or(0, |t0| t0 + secs);
    while clock_time().is_some_and(|t| t < end) {
        yield_now();
    }
}

fn put(name: &[u8], data: &[u8]) -> bool {
    let Ok(h) = open(name, OPEN_WRITE) else { return false };
    let w = write(h, data);
    close(h) == 0 && w == data.len() as i64
}

fn start(args: &[&[u8]]) -> Option<[u64; 4]> {
    let mut r = (args.len() as u32).to_le_bytes().to_vec();
    for a in args {
        r.extend_from_slice(a);
        r.push(0);
    }
    r.extend_from_slice(b"/\0");
    let mut h = [0; 4];
    (launch(&r, 0, &mut h) == 0).then_some(h)
}

/// One agent session on `project`: each step acts when an agent line starts with its text.
fn session(project: &str, steps: &[(&str, Act)]) {
    debug(format!("sup session {project}").as_bytes());
    if project_create(project.as_bytes()) != 0 {
        debug(b"sup project failed");
        return;
    }
    let Some(h) = start(&[b"Agent", project.as_bytes()]) else {
        debug(b"sup agent launch failed");
        return;
    };
    let (mut next, mut held, mut m) = (0, Vec::new(), [0; CHUNK]);
    loop {
        let n = recv(h[2], &mut m);
        if n < 0 {
            break;
        }
        held.extend_from_slice(&m[..n as usize]);
        while let Some(i) = held.iter().position(|&b| b == b'\n') {
            let l: Vec<u8> = held.drain(..=i).take(i).collect();
            debug(&l);
            let Some((on, act)) = steps.get(next) else { continue };
            if l.strip_prefix(b"agent ").is_some_and(|r| r.starts_with(on.as_bytes())) {
                next += 1;
                let (secs, t) = match act {
                    Act::Send(t) => (0, t),
                    Act::Later(s, t) => (*s, t),
                };
                pause(secs);
                send(h[1], format!("{t}\n").as_bytes());
            }
        }
    }
    let code = wait(h[0]);
    for x in &h[..3] {
        close(*x);
    }
    debug(format!("sup session {project} exit {code}").as_bytes());
}

/// A session that gives `task` and quits at the first work state after it.
fn task(project: &str, task: &'static str) {
    session(project, &[("work waiting no task yet", Act::Send(task)), ("work ", Act::Send("quit"))]);
}

fn main() -> u32 {
    let a: Vec<&[u8]> = args().collect();
    let txt = |b: &[u8]| String::from(core::str::from_utf8(b).unwrap_or("?"));
    let (size, crc, rest) = match &a[..] {
        [s, c, rest @ ..] => (*s, *c, rest),
        _ => return 2,
    };
    let m = [b"name=Agent\nabi=1\nversion=1\nsize=", size, b"\ncrc=", crc, b"\n"].concat();
    if project_create(b"Pkg") != 0 || !put(b"Pkg/App.TXT", &m) || app_install(b"Pkg", 1) != 0 {
        debug(b"sup setup failed");
        return 1;
    }
    debug(b"sup setup ready");
    let cfg = |host: &str, extra: &str| put(b"Agent.CFG", format!("model dns 443 {host} fixture-model\n{extra}").as_bytes());
    let hosts = |l: String| put(b"Hosts.TST", format!("{l}\n").as_bytes());
    match rest {
        [b"fixture", good, rogue, silent] => {
            let (good, rogue, silent) = (txt(good), txt(rogue), txt(silent));
            cfg("tls.test", "");
            hosts(format!("tls.test 10.0.2.2:{good}"));
            task("Good", "Direct good.");
            cfg("wrong.test", "");
            hosts(format!("wrong.test 10.0.2.2:{good}"));
            task("Wrong", "Direct wrong.");
            cfg("tls.test", "");
            hosts(format!("tls.test 10.0.2.2:{rogue} 10.0.2.2:{good}"));
            task("Stale", "Direct stale.");
            hosts(format!("tls.test 10.0.2.2:{good}"));
            task("Refusal", "Direct refusal.");
            task("Truncated", "Direct truncated.");
            task("Drop", "Direct drop.");
            session(
                "Cancel",
                &[
                    ("work waiting no task yet", Act::Send("Direct cancel.")),
                    ("exchange 1 inference", Act::Later(3, "cancel")),
                    ("work cancelled", Act::Send("retry")),
                    ("work ", Act::Send("quit")),
                ],
            );
            cfg("tls.test", "limits 8 1800\n");
            hosts(format!("tls.test 10.0.2.2:{silent}"));
            task("Timeout", "Direct timeout.");
        }
        [b"live", model] => {
            let line = format!("model dns 443 api.anthropic.com {}\ntokens 64\n", txt(model));
            if !put(b"Agent.CFG", line.as_bytes()) {
                return 1;
            }
            task("Live", "Answer in one short sentence: what is TempleOS?");
        }
        _ => return 2,
    }
    0
}
