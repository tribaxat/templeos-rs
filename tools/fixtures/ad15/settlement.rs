//! Run Session's real binding, queue and reply path. Substitute only the
//! publication callback. A separate stderr barrier orders the contested sends.
use super::*;

pub fn run(mode: &[u8]) -> u32 {
    let mut buf = [0; CHUNK];
    if mode == b"child" {
        for (id, want) in [b"install 1 -8\n".as_slice(), b"install 2 0\n", b"install 3 recovery\n"]
            .into_iter().enumerate() {
            let id = id + 1;
            if stdin(&mut buf) != 2 { return 1; }
            if id == 1 { stdout(b"open Fence"); }
            stdout(format!("arm Fence {id} 9999999999").as_bytes());
            stdout(format!("install Fence {id}").as_bytes());
            stdout(b"panel inert diagnostic");
            if id == 1 { stdout(b"cancel Fence"); }
            stderr(b"ready");
            if stdin(&mut buf) != want.len() as i64 || &buf[..want.len()] != want { return 2; }
        }
        return 0;
    }
    if project_create(b"Fence") != 0 || files_write(&[(b"Fence/Build.REC", b"fixture")]) != 1 {
        return 3;
    }
    let mut h = [0; 4];
    if spawn(1, SPAWN_STDERR, &mut h) != 0 { return 4; }
    let mut panel = Panel { h, binding: Binding::default(), build: None, pending: None };
    for (i, expected) in [0, 1, 1].into_iter().enumerate() {
        send(h[1], b"go");
        if recv(h[3], &mut buf) != 5 { return 5; }
        let mut calls = 0;
        panel.pump_with(|bytes, _| {
            if bytes == b"Fence\0fixture" { calls += 1; }
            if i == 2 { E_RECOVERY } else { 0 }
        });
        if calls != expected { return 6; }
    }
    if wait(h[0]) != 0 { return 7; }
    for handle in h { close(handle); }
    debug(b"settlement queued cancel, committed and recovery passed");
    0
}
