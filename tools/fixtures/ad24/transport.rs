//! Two independent AD13 TLS exchanges and two TCP refusal controls.
#![no_std]
#![no_main]
extern crate alloc;
#[path = "../../sdk/tos.rs"]
mod tos;
use tls::{Client, Error, Transport, rustls};

struct Tcp([u64; 2]);

impl Drop for Tcp {
    fn drop(&mut self) {
        for handle in self.0 {
            tos::close(handle);
        }
    }
}

impl Transport for Tcp {
    fn send(&mut self, bytes: &[u8]) -> Result<(), Error> {
        for part in bytes.chunks(tos::CHUNK) {
            if tos::send(self.0[0], part) < 0 {
                return Err(Error::Io);
            }
        }
        Ok(())
    }

    fn recv(&mut self, buf: &mut [u8]) -> Result<usize, Error> {
        let cap = buf.len().min(tos::CHUNK);
        match tos::recv(self.0[1], &mut buf[..cap]) {
            tos::E_CLOSED => Ok(0),
            n if n < 0 => Err(Error::Io),
            n => Ok(n as usize),
        }
    }
}

fn connect(last: u8, port: u16) -> Result<Tcp, i64> {
    dial([10, 0, 2, last], port)
}

fn dial(ip: [u8; 4], port: u16) -> Result<Tcp, i64> {
    // Agent retries E_LIMIT through EXCHANGE_SECS (klib/src/agent.rs).
    let end = tos::clock_time().unwrap_or(0) + 120;
    loop {
        match tos::tcp_connect(ip, port) {
            Err(tos::E_LIMIT) if tos::clock_time().unwrap_or(u64::MAX) < end => tos::yield_now(),
            other => return other.map(Tcp),
        };
    }
}

fn exchange(turn: u8) -> Result<bool, Error> {
    let mut roots = rustls::RootCertStore::empty();
    let ca = include_bytes!("../../../tls/tests/certs/ca.der");
    roots
        .add(rustls::pki_types::CertificateDer::from(&ca[..]))
        .map_err(|_| Error::Io)?;
    let cfg = tls::config(roots, tos::clock_time)?;
    let tcp = connect(4, 8244).map_err(|e| {
        tos::debug(alloc::format!("connect failed {e}").as_bytes());
        Error::Io
    })?;
    let mut client = Client::connect(cfg, "tls.test", tcp)?;
    client.write(&[turn])?;
    let reply = client.read()?;
    client.close()?;
    Ok(reply.is_some_and(|bytes| bytes.as_slice() == [turn + 1]))
}

fn main() -> u32 {
    if cfg!(ad24_route_probe) {
        // Separate synthetic boot. No Author, credentials or provider traffic.
        for (ip, port, expected) in [
            ([10, 0, 2, 4], 47823, 4),
            ([10, 0, 2, 5], 443, 5),
            ([10, 0, 2, 6], 443, 6),
            ([10, 0, 2, 5], 443, 5),
            ([10, 0, 2, 6], 443, 6),
            ([10, 0, 2, 5], 443, 5),
            ([10, 0, 2, 6], 443, 6),
            ([10, 0, 2, 4], 443, 0),
            ([10, 0, 2, 2], 47823, 0),
            ([192, 168, 42, 7], 443, 0),
            ([203, 0, 113, 10], 443, 0),
        ] {
            let Ok(tcp) = dial(ip, port) else { return 2 };
            let mut buf = [0; tos::CHUNK];
            #[cfg(ad24_route_probe)]
            let data: &[u8] = match expected {
                5 => include_bytes!("hello5.bin"),
                6 => include_bytes!("hello6.bin"),
                _ => b"?",
            };
            #[cfg(not(ad24_route_probe))]
            let data = b"?";
            let mut n = 0;
            for part in data.chunks(tos::CHUNK) {
                n = tos::send(tcp.0[0], part);
                if n < 0 { break; }
            }
            let n = if n < 0 { n } else { tos::recv(tcp.0[1], &mut buf) };
            tos::debug(alloc::format!("route {ip:?} {port} {n} {}", buf[0]).as_bytes());
            if n != (if expected == 0 { tos::E_CLOSED } else { 1 }) || buf[0] != expected {
                return 3;
            }
        }
        return 0;
    }
    let mut failed = false;
    for turn in [1, 2] {
        let result = exchange(turn);
        tos::debug(alloc::format!("TLS turn {turn} {result:?}").as_bytes());
        failed |= !matches!(result, Ok(true));
    }
    for (ip, port) in [(4, 8245), (2, 8244)] {
        // tcp_connect hands out channels before the asynchronous connect finishes.
        let result = connect(ip, port).map(|tcp| {
            let sent = tos::send(tcp.0[0], b"?");
            if sent < 0 {
                return sent;
            }
            tos::recv(tcp.0[1], &mut [0; tos::CHUNK])
        });
        tos::debug(alloc::format!("blocked {ip} {port} {result:?}").as_bytes());
        failed |= result != Ok(tos::E_CLOSED);
    }
    u32::from(failed)
}
