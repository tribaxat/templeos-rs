//! The application AD14's remote-build test builds remotely (#57, docs/AD14-Remote-Build.md).
//! It is not built in place: the supervisor `sup.rs` puts it on drive C as `Remote/main.rs`
//! beside a copy of the SDK as `Remote/tos.rs`, the adapter uploads both, and the build service
//! compiles them. Once installed it writes one line to standard output and exits 9.
#![no_std]
#![no_main]

#[path = "tos.rs"]
mod tos;

fn main() -> u32 {
    tos::stdout(b"hello from a remote build\n");
    9
}
