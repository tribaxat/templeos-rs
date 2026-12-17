//! The supervisor of #622's direct Anthropic checks (docs/AD14-Model.md), in the user's place.
//! Arguments: `<agent size> <agent crc> fixture <good port> <second good port> <rogue port>
//! <silent port> <deaf port>` or `<agent size> <agent crc> live <model>`; image 1 of
//! `/Modern/Run.TXT` is the agent.
//!
//! It installs the agent as `Agent`, then for each case makes a workspace, writes `Agent.CFG`
//! with a `model dns` line and, for the fixture, the test build's `Hosts.TST`, and drives one
//! agent session through its standard input, logging every line the agent writes. The fixture
//! cases are good (text and a tool call; the name moves to the second good port between the two
//! exchanges), wrong (a certificate for another name), stale (a first address that never answers
//! the handshake, then one with an untrusted certificate, then the good one), refusal (with
//! `tokens 64` and `thinking off`), truncated (`max_tokens` after a whole tool call, with `tokens 9999`), refused (a
//! 404 for the model), drop (a cut stream), cancel (a stalled stream cancelled, then `retry`) and
//! timeout (a silent service). `live` runs one turn against api.anthropic.com resolved by guest
//! DNS, with `tokens 256` and `thinking off`.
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
    Lock,
    Settle(&'static [u8]),
    CloseAfterReceipt,
    /// Replaces the test build's `Hosts.TST`, as a DNS answer that changes.
    Hosts(String),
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

fn hosts(line: &str) -> bool {
    put(b"Hosts.TST", format!("{line}\n").as_bytes())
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
    if project_create(project.as_bytes()) != 0 {
        debug(b"sup project failed");
        return;
    }
    drive(project, steps);
}

fn drive(project: &str, steps: &[(&str, Act)]) {
    debug(format!("sup session {project}").as_bytes());
    let Some(h) = start(&[b"Agent", project.as_bytes()]) else {
        debug(b"sup agent launch failed");
        return;
    };
    let (mut next, mut held, mut m) = (0, Vec::new(), [0; CHUNK]);
    let mut measured = None;
    loop {
        let n = recv(h[2], &mut m);
        if n < 0 {
            break;
        }
        if matches!(project, "SendFail" | "FrameFail") && held.len() == CHUNK
            && m[..n as usize].starts_with(b"\n") {
            debug(b"sup partial result framed");
        }
        // Count complete IPC messages before debug truncates long lines.
        match &m[..n as usize] {
            msg if project == "CloseOutput" && msg == b"agent fixture pause control\n"
                || project == "CloseAfter" && msg == b"agent result 1 success\n" => {
                if project == "CloseAfter" { debug(b"sup read successful receipt before close"); }
                close(h[2]);
                send(h[1], b"\n");
                // Keep stdin open. A lost output channel alone must end Agent.
                if wait_timeout(&[h[0]], 5000) == 0 {
                    debug(b"sup output closure ended Agent");
                } else { cancel(h[0]); }
                break;
            }
            b"agent fixture pause control\n" if project == "LateRefuse" => {
                send(h[1], b"\n");
                pause(1);
                send(h[1], b"\xff\x02\x07fixturefixture-replacement");
                pause(2);
            }
            b"agent fixture pause receiver\n" => {
                measured = Some(0usize);
                if project == "CutExpiry" {
                    // Hold a replacement while the original result is stalled.
                    send(h[1], b"\xff\x02\x07fixturefixture-replacement");
                }
                pause(2);
                if matches!(project, "CutCancel" | "CutExpiry") {
                    // Never drain stdout. Observe the stop on disk while
                    // the child is still alive, then interrupt and reopen.
                    let expected = if project == "CutCancel" {
                        send(h[1], b"cancel\n");
                        "cancelled"
                    } else { "limited" };
                    let path = format!("{project}.WRK");
                    let until = clock_time().unwrap_or(0).saturating_add(5);
                    while clock_time().is_some_and(|t| t < until) {
                        if let Ok(data) = read_file(path.as_bytes(), 1 << 20)
                            && data.split(|&b| b == b'\n').nth(2) == Some(format!("status {expected}").as_bytes())
                            && wait_poll(&[h[0]]) == 1 {
                            debug(format!("sup stalled durable {expected}").as_bytes());
                            break;
                        }
                        yield_now();
                    }
                    cancel(h[0]);
                    break;
                }
                if project == "StopOutput" {
                    send(h[1], b"cancel\n");
                    pause(1);
                }
            }
            b"agent fixture filler\n" | b"\n" => {}
            msg if msg.strip_prefix(b"\n").unwrap_or(msg).starts_with(b"agent fixture result queue full\n") => {
                if let Some(bytes) = measured.take() {
                    debug(format!("sup stalled output bytes {bytes}").as_bytes());
                }
            }
            _ => if let Some(bytes) = &mut measured { *bytes += n as usize; },
        }
        held.extend_from_slice(&m[..n as usize]);
        while let Some(i) = held.iter().position(|&b| b == b'\n') {
            let l: Vec<u8> = held.drain(..=i).take(i).collect();
            debug(&l);
            let Some((on, act)) = steps.get(next) else { continue };
            if l.strip_prefix(b"agent ").is_some_and(|r| r.starts_with(on.as_bytes())) {
                next += 1;
                match act {
                    Act::CloseAfterReceipt => {
                        send(h[1], &[0xfe]);
                        send(h[1], b"install 0\n");
                        close(h[1]);
                    }
                    Act::Settle(receipt) => {
                        send(h[1], &[0xfe]);
                        send(h[1], &[0xff]);
                        pause(1);
                        send(h[1], receipt);
                    }
                    Act::Lock => {
                        pause(3);
                        send(h[1], &[0xff]);
                    }
                    Act::Send(t) => _ = send(h[1], format!("{t}\n").as_bytes()),
                    Act::Later(s, t) => {
                        pause(*s);
                        send(h[1], format!("{t}\n").as_bytes());
                    }
                    Act::Hosts(l) => {
                        if hosts(l) {
                            debug(b"sup hosts changed");
                        }
                    }
                }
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
    if rest == [b"resume".as_slice()] {
        // The first boot installed the agent and left Recover's model profile on disk.
        debug(b"sup reboot");
        drive("Recover", &[("work ", Act::Send("resume")), ("work ", Act::Send("quit"))]);
        return 0;
    }
    let m = [b"name=Agent\nabi=1\nversion=1\nsize=", size, b"\ncrc=", crc, b"\n"].concat();
    if project_create(b"Pkg") != 0 || !put(b"Pkg/App.TXT", &m) || app_install(b"Pkg", 1) != 0 {
        debug(b"sup setup failed");
        return 1;
    }
    debug(b"sup setup ready");
    let cfg = |host: &str, extra: &str| put(b"Agent.CFG", format!("model dns 443 {host} fixture-model\n{extra}").as_bytes());
    match rest {
        [b"fixture", good, good2, rogue, silent, deaf] => {
            let [good, good2, rogue, silent, deaf] = [good, good2, rogue, silent, deaf].map(|p| txt(p));
            hosts(&format!("tls.test 10.0.2.2:{good}"));
            if !put(b"Agent.CFG", format!("model dns 443 tls.test {}\n", "m".repeat(CHUNK)).as_bytes()) {
                return 13;
            }
            task("CloseAfter", "Long model.");
            drive("CloseAfter", &[("work ", Act::Send("quit"))]);
            cfg("tls.test", "");
            hosts(&format!("tls.test 10.0.2.2:{good}"));
            session(
                "Good",
                &[
                    ("work waiting no task yet", Act::Send("Direct good.")),
                    ("tool 1 list", Act::Hosts(format!("tls.test 10.0.2.2:{good2}"))),
                    ("work ", Act::Send("quit")),
                ],
            );
            cfg("wrong.test", "");
            hosts(&format!("wrong.test 10.0.2.2:{good}"));
            task("Wrong", "Direct wrong.");
            cfg("tls.test", "");
            hosts(&format!("tls.test 10.0.2.2:{deaf} 10.0.2.2:{rogue} 10.0.2.2:{good}"));
            task("Stale", "Direct stale.");
            hosts(&format!("tls.test 10.0.2.2:{good}"));
            cfg("tls.test", "tokens 64\nthinking off\n");
            task("Refusal", "Direct refusal.");
            cfg("tls.test", "tokens 9999\n");
            task("Truncated", "Direct truncated.");
            cfg("tls.test", "");
            task("Refused", "Direct refused.");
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
            hosts(&format!("tls.test 10.0.2.2:{silent}"));
            task("Timeout", "Direct timeout.");
        }
        [b"responses", port] => {
            hosts(&format!("tls.test 10.0.2.2:{}", txt(port)));
            cfg("tls.test", "");
            task("Switch", "Switch");
            put(b"Agent.CFG", b"model dns 443 tls.test openai-fixture\ntokens 256\n");
            drive("Switch", &[("work ", Act::Send("retry")), ("work ", Act::Send("quit"))]);
            task("Round", "Round");
            task("Replay", "Replay");
            task("Broken", "Broken");
            task("Rate", "Rate");
            task("Late", "Late");
            task("Cut", "Cut");
            task("Plain", "Plain");
            task("Framing", "Framing");
            task("Shutdown", "Shutdown");
            session("Cancel", &[
                ("work waiting no task yet", Act::Send("Cancel")),
                ("exchange 1 inference", Act::Later(3, "cancel")),
                ("work cancelled", Act::Send("retry")),
                ("work ", Act::Send("quit")),
            ]);
            // A complete tool call buffered before the final HTTP chunk is still
            // provisional. Revocation must prevent dispatch and a fresh retry.
            session("Revoke", &[
                ("work waiting no task yet", Act::Send("Revoke")),
                ("exchange 1 inference", Act::Lock),
                ("native locked", Act::Send("retry")),
                ("work incomplete model unavailable", Act::Send("quit")),
            ]);
            for name in ["OutputLock", "OutputExpiry", "StoreLock", "StreamExpiry", "FeedLock", "Receipt", "Unknown",
                         "EditLock", "ResultLock", "ResultExpiry", "ReceiptCancel", "SingleIo", "BatchIo",
                         "ConflictLock", "FailedLock", "ConflictCancel", "FailedCancel", "AfterResult",
                         "RefuseResult", "UncertainStore", "KeepOutput", "NextCancel", "BeforeOutput", "MidOutput",
                         "OpenOutput", "StopOutput", "CutExpiry", "CutCancel", "StopRefuse", "StopIo", "LastSlot",
                         "PatchFence", "PatchWait", "CancelRefuse", "CancelIo", "SendFail", "FrameFail",
                         "LateRefuse", "CloseOutput", "CloseAfter", "EncodeExpiry"] {
                let output = matches!(name, "BeforeOutput" | "MidOutput" | "OpenOutput" | "StopOutput"
                    | "CutExpiry" | "CutCancel" | "StopRefuse" | "StopIo" | "SendFail" | "FrameFail");
                let queued = matches!(name, "ReceiptCancel" | "ConflictCancel" | "FailedCancel" | "NextCancel"
                    | "LastSlot" | "CancelRefuse" | "CancelIo" | "EncodeExpiry");
                let patch_recovery = matches!(name, "PatchFence" | "PatchWait");
                if matches!(name, "ResultLock" | "ResultExpiry" | "KeepOutput") || output {
                    let prefix = if output { "p".repeat(CHUNK) } else { String::new() };
                    if project_create(name.as_bytes()) != 0 ||
                        !put(format!("{name}/proof.txt").as_bytes(), format!("{prefix}private-result-marker").as_bytes()) { return 8; }
                    drive(name, &[("work waiting no task yet", Act::Send(name)), ("work ", Act::Send("quit"))]);
                } else if queued {
                    session(name, &[("work waiting no task yet", Act::Send(name)),
                                    ("fixture awaiting cancellation", Act::Send("cancel")),
                                    ("work ", Act::Send("quit"))]);
                } else {
                    task(name, name);
                }
                let Ok(work) = read_file(format!("{name}.WRK").as_bytes(), 1 << 20) else { return 6 };
                if matches!(name, "CancelIo" | "ReceiptCancel" | "EncodeExpiry") {
                    let has_diff = work.windows(b"--- proof.txt\n+++ proof.txt".len())
                        .any(|w| w == b"--- proof.txt\n+++ proof.txt");
                    if has_diff != (name == "ReceiptCancel") { return 12; }
                    debug(format!("sup {name} stored diff {has_diff}").as_bytes());
                }
                let present = read_file(format!("{name}/proof.txt").as_bytes(), CHUNK + 128).is_ok();
                if present != (output || patch_recovery || matches!(name, "Receipt" | "Unknown" | "ResultLock" | "ResultExpiry" | "ReceiptCancel" | "SingleIo" | "BatchIo" | "RefuseResult" | "UncertainStore" | "KeepOutput" | "CancelRefuse" | "CancelIo" | "EncodeExpiry"))
                    || work.windows(b"private-result-marker".len()).any(|w| w == b"private-result-marker") != (output || name == "KeepOutput")
                    || work.windows(10).any(|w| w == b"stale-done") { return 7; }
                if name == "EditLock" {
                    if read_file(b"EditLock/concurrent.txt", 128).as_deref() != Ok(b"outside edit") { return 9; }
                    drive(name, &[("work ", Act::Send("quit"))]);
                }
                if name == "BatchIo" && read_file(b"BatchIo/also.txt", 128).is_err() { return 10; }
                if patch_recovery || name == "CancelRefuse" {
                    if patch_recovery && !work.windows(b"status incomplete\n".len()).any(|b| b == b"status incomplete\n") { return 11; }
                    drive(name, &[("work ", Act::Send("resume")), ("work ", Act::Send("retry")),
                                  ("work ", Act::Send("quit"))]);
                } else if name == "LastSlot" {
                    drive(name, &[("work ", Act::Send("resume")), ("work ", Act::Send("quit"))]);
                } else if output || queued || matches!(name, "RefuseResult" | "UncertainStore" | "AfterResult" | "ResultExpiry" | "KeepOutput" | "LateRefuse" | "CloseOutput" | "CloseAfter") {
                    drive(name, &[("work ", Act::Send("quit"))]);
                }
                debug(format!("sup effects checked {name}").as_bytes());
            }
            session("ClosedInstall", &[
                ("work waiting no task yet", Act::Send("ClosedInstall")),
                ("install? ", Act::CloseAfterReceipt),
            ]);
            for (name, receipt) in [("Installed", b"install 0\n".as_slice()), ("Recovery", b"install recovery\n")] {
                session(name, &[
                    ("work waiting no task yet", Act::Send(name)),
                    ("install? ", Act::Settle(receipt)),
                    ("native locked", Act::Send("quit")),
                ]);
            }
            put(b"Agent.CFG", b"model dns 443 tls.test openai-fixture text-only\ntokens 256\n");
            task("Live", "Answer in one short sentence: what is TempleOS?");
            put(b"Agent.CFG", b"model dns 443 tls.test openai-fixture\ntokens 256\n");
            session("Recover", &[
                ("work waiting no task yet", Act::Send("Recover")),
                ("work ", Act::Send("retry")),
                ("work ", Act::Send("quit")),
            ]);
        }
        [b"openai"] => {
            task("Live", "Answer in one short sentence: what is TempleOS?");
        }
        [b"live", model] => {
            let line = format!("model dns 443 api.anthropic.com {}\ntokens 256\nthinking off\n", txt(model));
            if !put(b"Agent.CFG", line.as_bytes()) {
                return 1;
            }
            task("Live", "Answer in one short sentence: what is TempleOS?");
        }
        _ => return 2,
    }
    0
}
