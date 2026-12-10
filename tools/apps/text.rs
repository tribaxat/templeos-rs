//! The modern profile's text commands, AD10 (#47, docs/AD10-Text-Contract.md): one image,
//! installed as `cat`, `grep`, `head`, `tail`, `wc`, `sort`, `uniq` and `diff`, that acts by
//! its first argument, the name it was launched as. `klib::text` holds the commands; this
//! file gives them the standard streams and the file service, resolving each path against
//! the current directory `app_launch` gave (`klib::shell::expand::join`).
#![no_std]
#![no_main]
extern crate alloc;

#[allow(dead_code)]
#[path = "../../klib/src/shell/mod.rs"]
mod shell;
#[path = "../../klib/src/text.rs"]
mod text;
#[path = "../sdk/tos.rs"]
mod tos;

use alloc::vec::Vec;
use text::{Fail, Src};
use tos::*;

/// The file service: `/` and the projects are its directories (AD8).
struct Service {
    cwd: Vec<u8>,
}

impl Service {
    /// The service's name of `path`: empty for `/`.
    fn name(&self, path: &[u8]) -> Vec<u8> {
        shell::expand::join(&self.cwd, path).split_off(1)
    }
}

fn fail(e: i64) -> Fail {
    match e {
        E_NOENT => Fail::NotFound,
        E_INVAL => Fail::InvalidName,
        E_LIMIT => Fail::Limit,
        _ => Fail::Read,
    }
}

impl text::Io for Service {
    fn open(&mut self, path: &[u8]) -> Result<u64, Fail> {
        let name = self.name(path);
        // A directory lists (into no room, so E_LIMIT unless it is empty); a file does not.
        let r = if name.contains(&b'/') {
            E_NOENT
        } else {
            dir_list(&name, &mut [])
        };
        if r >= 0 || r == E_LIMIT {
            return Err(Fail::IsDir);
        }
        tos::open(&name, OPEN_READ).map_err(fail)
    }

    fn read(&mut self, src: Src, buf: &mut [u8]) -> Result<usize, Fail> {
        let r = match src {
            Src::Stdin => match recv(block().handles[1], buf) {
                E_CLOSED => 0,
                r => r,
            },
            Src::File(h) => tos::read(h, buf),
        };
        usize::try_from(r).map_err(|_| Fail::Read)
    }

    fn close(&mut self, h: u64) {
        tos::close(h);
    }

    fn list(&mut self, path: &[u8]) -> Result<Option<Vec<u8>>, Fail> {
        let name = self.name(path);
        if name.contains(&b'/') {
            return Ok(None);
        }
        // shortcut: a listing past 64 KiB (about 1,700 names) is refused; grow the buffer on
        // E_LIMIT when a directory can hold that many.
        let mut buf = alloc::vec![0u8; 64 << 10];
        match dir_list(&name, &mut buf) {
            E_NOENT => Ok(None),
            n if n < 0 => Err(fail(n)),
            n => {
                buf.truncate(n as usize);
                buf.shrink_to_fit(); // `grep -r` keeps each level's listing while it descends
                Ok(Some(buf))
            }
        }
    }

    fn out(&mut self, bytes: &[u8]) -> bool {
        stdout(bytes) == 0
    }

    fn err(&mut self, bytes: &[u8]) -> bool {
        stderr(bytes) == 0
    }
}

fn main() -> u32 {
    let cwd = match cwd() {
        Some(d) if d.first() == Some(&b'/') => d.to_vec(),
        _ => Vec::from(&b"/"[..]),
    };
    let args: Vec<&[u8]> = args().collect();
    text::main(&mut Service { cwd }, &args)
}
