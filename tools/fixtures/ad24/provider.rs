//! Drive the AD15 agent through its normal commands. Never install the build result.
#![no_std]
#![no_main]
extern crate alloc;
#[cfg(plan_preflight)]
mod sample;
#[path = "../../sdk/tos.rs"]
mod tos;
use alloc::vec::Vec;
use tos::*;

#[cfg(any(siwc_fixture, plan_preflight))]
const ORDINARY: &[u8] = b"agent-work 1\nproject Local\nstatus done\nrev 0\nexchanges 1\n4:done\nprovenance 0 0\n\
rec 1 list success 0 0 8 0 0 0\n4:list\n5:guest\n2:ok\n8:sentinel\nassistant\n15:@tool list\n@end\nresult 1\nend\n";

#[cfg(any(siwc_fixture, plan_preflight))]
fn ordinary_intact() -> bool {
    read_file(b"Local.WRK", 512).as_deref() == Ok(ORDINARY)
}

fn put(name: &[u8], data: &[u8]) -> bool {
    let Ok(h) = open(name, OPEN_WRITE) else {
        return false;
    };
    let n = write(h, data);
    close(h) == 0 && n == data.len() as i64
}

fn main() -> u32 {
    let mut a = args();
    let (Some(id), Some(size), Some(crc)) = (a.next(), a.next(), a.next()) else {
        return 1;
    };
    let package = [
        b"name=Author\nabi=1\nversion=1\nsize=" as &[u8],
        size,
        b"\ncrc=",
        crc,
        b"\n",
    ]
    .concat();
    if !put(b"Pkg/App.TXT", &package)
        || app_install(b"Pkg", 1) != 0
        || !put(b"Agent.CFG", include_bytes!("Agent.CFG"))
    {
        return 2;
    }
    #[cfg(not(any(siwc_fixture, plan_preflight)))]
    if !put(b"Model.KEY", include_bytes!("Fixture.txt")) {
        return 2;
    }
    let mut h = [0; 4];
    #[cfg(any(siwc_fixture, plan_preflight))]
    if !put(b"Local.WRK", ORDINARY) {
        return 11;
    }
    #[cfg(any(siwc_fixture, plan_preflight))]
    let req = [
        &3u32.to_le_bytes()[..],
        b"Author\0:ad24-build-only\0Local\0/\0",
    ]
    .concat();
    #[cfg(not(any(siwc_fixture, plan_preflight)))]
    let req = [&2u32.to_le_bytes()[..], b"Author\0Local\0/\0"].concat();
    #[cfg(plan_preflight)]
    match a.next() {
        Some(b"negative") => return negative(&req),
        Some(b"restore") => return restore(&req),
        _ => {}
    }
    if launch(&req, 0, &mut h) != 0 {
        return 3;
    }
    #[cfg(plan_preflight)]
    {
        if !locked_local(h[1], h[2]) || wait(h[0]) != 0 || !ordinary_intact() {
            return 10;
        }
        for handle in &h[..3] {
            close(*handle);
        }
        return sample::build(id);
    }
    #[cfg(not(plan_preflight))]
    author(h, id)
}

#[cfg(plan_preflight)]
fn negative(req: &[u8]) -> u32 {
    let ordinary = [&2u32.to_le_bytes()[..], b"Author\0Local\0/\0"].concat();
    let wrong = [
        &3u32.to_le_bytes()[..],
        b"Author\0:ad24-build-only\0Pkg\0/\0",
    ]
    .concat();
    for (args, expected, code) in [
        (wrong.as_slice(), b"" as &[u8], 2),
        (req, b"agent AD24 requires the local SDK\n", 2),
        (
            ordinary.as_slice(),
            b"agent resume Local: 1 invocations, 1 exchanges, 0 interrupted\n",
            0,
        ),
    ] {
        if !check_author(args, expected, code) {
            return 14;
        }
    }
    debug(b"AD24 project, missing SDK and ordinary resume pass");
    0
}

#[cfg(plan_preflight)]
fn restore(req: &[u8]) -> u32 {
    let path = b"Local.AD24";
    if !put(path, ORDINARY)
        || !check_author(
            req,
            b"agent AD24 build-only Local\nagent retained state unusable: expected AD24 build-only record; nothing was changed\n",
            4,
        )
        || read_file(path, 512).as_deref() != Ok(ORDINARY)
    {
        return 18;
    }
    let mut marked = ORDINARY.to_vec();
    marked[..13].copy_from_slice(b"ad24-local 1\n");
    if !put(path, &marked) {
        return 19;
    }
    // The second launch reads the record rewritten by production Author.
    for _ in 0..2 {
        if !check_author(req, b"agent AD24 build-only Local\nagent resume Local: 1 invocations, 1 exchanges, 0 interrupted\n", 0)
            || !ordinary_intact() {
            return 20;
        }
    }
    debug(b"AD24 rejected ordinary history and resumed marked history");
    0
}

#[cfg(plan_preflight)]
fn check_author(args: &[u8], expected: &[u8], code: i64) -> bool {
    let mut h = [0; 4];
    if launch(args, 0, &mut h) != 0 || (code == 0 && send(h[1], b"quit\n") < 0) {
        return false;
    }
    let mut out = Vec::new();
    let mut buf = [0; CHUNK];
    loop {
        let n = recv(h[2], &mut buf);
        if n < 0 {
            break;
        }
        if n == 0 || out.len() + n as usize > 32768 {
            return false;
        }
        out.extend_from_slice(&buf[..n as usize]);
    }
    if wait(h[0]) != code
        || (if code == 0 {
            !out.starts_with(expected)
        } else {
            out != expected || !ordinary_intact()
        })
    {
        return false;
    }
    for handle in &h[..3] {
        close(*handle);
    }
    true
}

#[cfg(plan_preflight)]
fn locked_local(input: u64, output: u64) -> bool {
    let mut held = Vec::new();
    let mut chunk = [0; CHUNK];
    let mut local = false;
    let mut asked = false;
    let mut locked = false;
    loop {
        let n = recv(output, &mut chunk);
        if n < 0 {
            return locked && held.is_empty();
        }
        if n == 0 || held.len() + n as usize > 32768 {
            return false;
        }
        held.extend_from_slice(&chunk[..n as usize]);
        while let Some(i) = held.iter().position(|&b| b == b'\n') {
            let line = &held[..i];
            if line.starts_with(b"agent AD24 ") {
                debug(line);
            } else if line.starts_with(b"agent work new ") {
                if local || line != b"agent work new Local" {
                    return false;
                }
                debug(line);
                local = true;
            } else if line == b"agent work waiting no task yet" {
                if !local || asked || send(input, &[0xff]) < 0 {
                    return false;
                }
                asked = true;
            } else if line.starts_with(b"agent native ") {
                if !asked || locked || line != b"agent native locked none build local" {
                    return false;
                }
                debug(line);
                if send(input, b"quit\n") < 0 {
                    return false;
                }
                locked = true;
            }
            held.drain(..=i);
        }
    }
}

#[cfg(not(plan_preflight))]
fn author(h: [u64; 4], id: &[u8]) -> u32 {
    let mut prompt = [b"Session " as &[u8], id, b". "].concat();
    for path in [&b"Local/Task.txt"[..], b"Local/Device.txt"] {
        let Ok(mut bytes) = read_file(path, 4096) else {
            return 4;
        };
        for b in &mut bytes {
            if *b == b'\n' {
                *b = b' ';
            }
        }
        prompt.extend(bytes);
    }
    prompt.push(b'\n');
    debug(&[b"session " as &[u8], id, b" attempt 1"].concat());
    let mut held = Vec::new();
    let mut chunk = [0; CHUNK];
    let mut started = false;
    let mut stopped = false;
    #[cfg(siwc_fixture)]
    let mut pairing = false;
    loop {
        let n = recv(h[2], &mut chunk);
        if n < 0 {
            break;
        }
        held.extend_from_slice(&chunk[..n as usize]);
        while let Some(i) = held.iter().position(|&b| b == b'\n') {
            let line = &held[..i];
            #[cfg(siwc_fixture)]
            if line.starts_with(b"agent install?") || line.starts_with(b"agent launch?") {
                return 17;
            }
            #[cfg(siwc_fixture)]
            if let Some(tool) = line.strip_prefix(b"agent tool ") {
                // The first published record precedes the notice. A restart
                // here must not recover a prohibited call as an unknown effect.
                let mut parts = tool.split(|&c| c == b' ');
                let (Some(id), Some(name)) = (parts.next(), parts.next()) else {
                    return 11;
                };
                if !matches!(id, b"1" | b"2") {
                    let Ok(state) = read_file(b"Local.AD24", 512 << 10) else {
                        return 11;
                    };
                    let record =
                        [b"\nrec " as &[u8], id, b" ", name, b" refused - 0 0 0 "].concat();
                    if !ordinary_intact()
                        || !state.starts_with(b"ad24-local 1\n")
                        || !state.windows(record.len()).any(|w| w == record)
                    {
                        return 12;
                    }
                }
            }
            if [
                b"agent exchange " as &[u8],
                b"agent tool ",
                b"agent result ",
                b"agent work ",
                b"agent end ",
            ]
            .iter()
            .any(|prefix| line.starts_with(prefix))
                && line.len() < 250
            {
                debug(line);
            }
            #[cfg(siwc_fixture)]
            let ready = line.starts_with(b"agent native chatgpt 1 ready ") && pairing;
            #[cfg(not(siwc_fixture))]
            let ready = line == b"agent work waiting no task yet";
            #[cfg(siwc_fixture)]
            if line == b"agent work waiting no task yet" && !pairing {
                pairing = true;
                if send(h[1], include_bytes!("Login.bin")) < 0 {
                    return 8;
                }
            } else if line == b"agent native chatgpt signed out" && stopped {
                debug(line);
                send(h[1], b"quit\n");
            } else if line.starts_with(b"agent native chatgpt 1 failed")
                || line.starts_with(b"agent native refused")
                || line.starts_with(b"agent native revocation unconfirmed")
            {
                return 9;
            }
            if ready && !started {
                started = true;
                if send(h[1], &prompt) < 0 {
                    return 5;
                }
            } else if started && !stopped && line.starts_with(b"agent work ") {
                stopped = true;
                #[cfg(siwc_fixture)]
                send(h[1], &[0xff]);
                #[cfg(not(siwc_fixture))]
                send(h[1], b"quit\n");
            }
            held.drain(..=i);
        }
        if held.len() > 32768 {
            return 6;
        }
    }
    let code = wait(h[0]);
    #[cfg(siwc_fixture)]
    if !ordinary_intact() {
        return 13;
    }
    for handle in &h[..3] {
        close(*handle);
    }
    if stopped && code == 0 { 0 } else { 7 }
}
