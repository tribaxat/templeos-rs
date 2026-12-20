//! Trusted transport probe only. No device grant and no agent credentials.
#![no_std]
#![no_main]
extern crate alloc;
#[path = "../../sdk/tos.rs"]
mod tos;

fn exchange(port: u16, byte: u8) -> Result<u8, i64> {
    let end = tos::clock_time().unwrap_or(0) + 20;
    let [tx, rx] = loop {
        match tos::tcp_connect([10, 0, 2, 4], port) {
            Err(tos::E_LIMIT) if tos::clock_time().unwrap_or(u64::MAX) < end => tos::yield_now(),
            other => break other?,
        };
    };
    let mut reply = [0; tos::CHUNK];
    let n = if tos::send(tx, &[byte]) == 1 {
        tos::recv(rx, &mut reply)
    } else {
        tos::E_IO
    };
    tos::close(tx);
    tos::close(rx);
    if n == 1 { Ok(reply[0]) } else { Err(n) }
}

fn main() -> u32 {
    for (port, byte) in [(8244, b'a'), (8244, b'b'), (8245, b'c')] {
        let result = exchange(port, byte);
        tos::debug(alloc::format!("mock {port} {byte} {result:?}").as_bytes());
    }
    0
}
