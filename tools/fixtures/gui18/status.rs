//! GUI18 (#369) scenario, the supervisor of `test_gui18_status.py`. Image 1 is the stand-in
//! agent (`tools/fixtures/gui18/agent.rs`), named `Agent`.
//!
//! It opens a window and logs every launcher entry the panel queues as `gui18 launch <entry>`
//! without starting it. Keys in its window: `a` starts the agent, `x` ends its input so it
//! exits, `f` makes it fault, `q` ends the boot. Each end is waited for and logged.
#![no_std]
#![no_main]
extern crate alloc;

#[path = "../../sdk/tos.rs"]
mod tos;

use tos::*;

/// The running agent's process and input handles.
struct Agent {
    h: [u64; 4],
}

impl Agent {
    /// Ends the agent by `msg` (`None` closes its input) and logs its exit code.
    fn end(self, msg: Option<&[u8]>) {
        let [proc, to, from, err] = self.h;
        match msg {
            Some(m) => {
                send(to, m);
            }
            None => {
                close(to);
            }
        }
        let code = wait(proc);
        debug(alloc::format!("gui18 agent ended {code}").as_bytes());
        for h in [proc, to, from, err] {
            close(h);
        }
    }
}

fn serve(w: u64) -> bool {
    debug(b"gui18 ready");
    let mut agent: Option<Agent> = None;
    loop {
        let mut b = [0u8; ENTRY_MAX];
        let n = shell_poll(&mut b);
        if n > 0 {
            debug(&[&b"gui18 launch "[..], &b[..n as usize]].concat());
        }
        while let Ok(Some(ev)) = window_event(w) {
            if ev[0] != EV_KEY || ev[2] != 0 {
                continue;
            }
            match (ev[1] as u8, agent.take()) {
                (b'q', None) => return true,
                (b'a', None) => {
                    let mut h = [0; 4];
                    if spawn(1, 0, &mut h) != 0 {
                        return false;
                    }
                    debug(b"gui18 agent started");
                    agent = Some(Agent { h });
                }
                (b'x', Some(a)) => a.end(None),
                (b'f', Some(a)) => a.end(Some(b"fault")),
                (_, a) => agent = a,
            }
        }
        yield_now();
    }
}

fn main() -> u32 {
    let ok = match window_create(200, 60) {
        Ok(w) => {
            window_title(w, b"gui18 supervisor");
            serve(w)
        }
        Err(_) => false,
    };
    debug(if ok { b"gui18 pass" } else { b"gui18 fail" });
    debug(b"gui18 done");
    debug(b"screen");
    loop {
        yield_now();
    }
}
