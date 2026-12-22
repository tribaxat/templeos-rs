//! `wasi run MODULE ARG...` runs a single project module with the shell's streams. An installed
//! module package (AD26.3) runs the same way: the kernel starts this runtime under the package's
//! name and arguments, with the module as the start block's fourth handle.
//! The AD17 runtime (T6, #323, docs/AD17-WASI.md, decision I105): runs WebAssembly modules,
//! `rustc.wasm` and `wild.wasm` of the SDK volume, with Wasmi (D25) and the `wasirt` WASI layer,
//! one after the other in one process, so their temporary files stay in its memory.
//!
//! `wasi [--map GUEST=SRC]... [--env NAME=VALUE]... MODULE ARG... [--then MODULE ARG...]...`
//!
//! `--map` shows a source at the guest directory GUEST: `L:` (or `L:/<dir>`) the SDK volume,
//! read-only; `.` the project of the current directory; any other name that project. Every
//! other guest path, `/tmp` among them, is memory. MODULE is a guest path; each module runs
//! with its own arguments, its first argument being MODULE's name without `.wasm`. The status
//! is the first module status that is not 0, or the last one; 125 when a module cannot be
//! loaded or traps, and for a usage error. Built with `--cfg tos_heap` against `wasirt`
//! (docs/Commands.md).
#![no_std]
#![no_main]
extern crate alloc;

#[path = "../sdk/tos.rs"]
mod tos;
use alloc::boxed::Box;
use alloc::vec::Vec;
use core::alloc::{GlobalAlloc, Layout};
use tos::*;
use wasirt::{Src, Sys, Wasi};

/// The stack the runtime runs on, in place of the process's 64 KiB.
/// shortcut: no guard page below it (a later `map_anon` may take the page under it); 8 MiB is
/// far above what Wasmi's translator and the host calls use; upgrade if a fault shows otherwise.
const STACK: usize = 8 << 20;
const FAILED: u32 = 125;

/// Free lists of blocks of 16 bytes to 32 KiB, a power of two each, carved from regions of at
/// least 64 KiB; anything larger is its own `map_anon` region. Blocks are never given back to
/// the kernel: a run of `rustc.wasm` makes millions of small allocations, which `tos::Pages`
/// would each round to a page and a system call. One thread, so no lock.
struct Heap;
const CLASSES: usize = 12;
static mut FREE: [usize; CLASSES] = [0; CLASSES];

fn class(l: Layout) -> Option<usize> {
    let s = l.size().max(l.align()).max(16).next_power_of_two();
    // Blocks above a page are only page-aligned, so a larger alignment goes to `Pages`, which
    // refuses it.
    (s <= 1 << (CLASSES + 3) && l.align() <= 4096).then(|| s.trailing_zeros() as usize - 4)
}

// SAFETY: a block of class `c` is `16 << c` bytes, aligned to that size up to 4 KiB (regions
// are page-aligned and carved in whole blocks), so it holds the layout; it is handed out once
// until `dealloc` returns it. Large blocks are `Pages` regions, page-aligned, of their size.
unsafe impl GlobalAlloc for Heap {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        let Some(c) = class(l) else {
            // SAFETY: `Pages` refuses alignments above a page.
            return unsafe { Pages.alloc(l) };
        };
        let size = 16 << c;
        // SAFETY: one thread; the list holds free blocks of this class only.
        unsafe {
            let head = &raw mut FREE[c];
            if *head == 0 {
                let len = (64 << 10).max(8 * size);
                let r = sc(10, len as u64, 0, 0, 0);
                if r < 0 {
                    return core::ptr::null_mut();
                }
                for b in (r as usize..r as usize + len).step_by(size).rev() {
                    *(b as *mut usize) = *head;
                    *head = b;
                }
            }
            let b = *head;
            *head = *(b as *const usize);
            b as *mut u8
        }
    }

    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        match class(l) {
            // SAFETY: `p` is a block of this class that `alloc` gave out.
            Some(c) => unsafe {
                *(p as *mut usize) = FREE[c];
                FREE[c] = p as usize;
            },
            // SAFETY: as `alloc`.
            None => unsafe { Pages.dealloc(p, l) },
        }
    }

    unsafe fn realloc(&self, p: *mut u8, l: Layout, size: usize) -> *mut u8 {
        // SAFETY: the caller's layout with the new size is valid (GlobalAlloc's contract).
        let new = unsafe { Layout::from_size_align_unchecked(size, l.align()) };
        if class(l).is_some() && class(l) == class(new) {
            return p; // the block already holds the new size
        }
        // SAFETY: as the default `realloc`: a new block, the old bytes, the old block freed.
        unsafe {
            let q = self.alloc(new);
            if !q.is_null() {
                core::ptr::copy_nonoverlapping(p, q, l.size().min(size));
                self.dealloc(p, l);
            }
            q
        }
    }
}

#[global_allocator]
static HEAP: Heap = Heap;

/// The file service and the SDK volume through the SDK's calls.
#[derive(Default)]
struct Guest {
    calibration: Option<(u64, u64)>,
    last_ns: u64,
}

fn ticks() -> u64 {
    // SAFETY: the guest permits ring 3 reads of the time stamp counter.
    unsafe { core::arch::x86_64::_rdtsc() }
}

// Measure one complete RTC second once per process. Bound a stuck clock and
// reject skipped/backward seconds instead of returning raw ticks as nanoseconds.
fn calibrate() -> Option<(u64, u64)> {
    let mut second = clock_time()?;
    let mut start = None;
    let initial = ticks();
    for _ in 0..2_000_000 {
        let next = clock_time()?;
        let now = ticks();
        if now.checked_sub(initial)? > 32_000_000_000 {
            break;
        }
        if next != second {
            if next != second.checked_add(1)? {
                return None;
            }
            if let Some(first) = start {
                let hz = now.checked_sub(first)?;
                return (hz > 0).then_some((first, hz));
            }
            start = Some(now);
            second = next;
        }
        yield_now();
    }
    None
}

impl Sys for Guest {
    fn input(&mut self) -> Result<Vec<u8>, i64> {
        let mut chunk = [0; CHUNK];
        match stdin(&mut chunk) {
            E_CLOSED => Ok(Vec::new()),
            e if e < 0 => Err(e),
            n => Ok(chunk[..n as usize].to_vec()),
        }
    }
    fn read(&mut self, path: &[u8]) -> Result<Vec<u8>, i64> {
        read_file(path, FILE_MAX)
    }
    fn create(&mut self, path: &[u8]) -> Result<u64, i64> {
        open(path, OPEN_WRITE)
    }
    fn commit(&mut self, h: u64, data: &[u8]) -> Result<(), i64> {
        let r = write(h, data);
        if r < 0 {
            // Closing would write what the handle holds, nothing; kept open, the handle is
            // dropped unwritten when the process ends, and the file stays as it was.
            return Err(r);
        }
        match close(h) {
            0 => Ok(()),
            e => Err(e),
        }
    }
    fn remove(&mut self, path: &[u8]) -> Result<(), i64> {
        match remove(path) {
            0 => Ok(()),
            e => Err(e),
        }
    }
    fn rename(&mut self, from: &[u8], to: &[u8]) -> Result<(), i64> {
        match rename(from, to) {
            0 => Ok(()),
            e => Err(e),
        }
    }
    fn list(&mut self, project: &[u8]) -> Result<Vec<Vec<u8>>, i64> {
        // `dir_list` gives up to 4,096 entries, a kind byte, a name of at most 37 bytes and NUL.
        let mut buf = alloc::vec![0u8; 4096 * 39];
        let n = dir_list(project, &mut buf);
        let n = usize::try_from(n).map_err(|_| n)?;
        Ok(buf[..n]
            .split(|&c| c == 0)
            .filter_map(|e| e.strip_prefix(b"f"))
            .map(<[u8]>::to_vec)
            .collect())
    }
    fn sdk_open(&mut self, path: &[u8]) -> Result<u64, i64> {
        open(path, OPEN_SDK)
    }
    fn sdk_read(&mut self, h: u64, off: u64, buf: &mut [u8]) -> Result<usize, i64> {
        let n = read_at(h, off, buf);
        usize::try_from(n).map_err(|_| n)
    }
    fn close(&mut self, h: u64) {
        close(h);
    }
    fn output(&mut self, fd: u32, bytes: &[u8]) {
        let _ = self.try_output(fd, bytes);
    }
    fn try_output(&mut self, fd: u32, bytes: &[u8]) -> Result<usize, i64> {
        let h = block().handles[if fd == 1 { 0 } else { 2 }];
        let mut sent = 0;
        for chunk in bytes.chunks(CHUNK) {
            let r = send(h, chunk);
            if r < 0 {
                return if sent == 0 { Err(r) } else { Ok(sent) };
            }
            sent += chunk.len();
        }
        Ok(sent)
    }
    fn now(&mut self, realtime: bool) -> u64 {
        if realtime {
            clock_time().unwrap_or(0).saturating_mul(1_000_000_000)
        } else {
            ticks() // AD17 compiler timing only
        }
    }
    fn project_time(&mut self, realtime: bool) -> Option<u64> {
        if realtime {
            return clock_time()?.checked_mul(1_000_000_000);
        }
        if self.calibration.is_none() {
            self.calibration = Some(calibrate()?);
        }
        let (first, hz) = self.calibration?;
        let ns = u128::from(ticks().saturating_sub(first)) * 1_000_000_000 / u128::from(hz);
        self.last_ns = self.last_ns.max(u64::try_from(ns).ok()?);
        Some(self.last_ns)
    }
    fn entropy(&mut self, bytes: &mut [u8]) -> Option<()> {
        use core::arch::x86_64::{__cpuid, _rdrand64_step};
        let cpu = __cpuid(0);
        if cpu.eax < 1 {
            return None;
        }
        let features = __cpuid(1);
        let amd =
            [cpu.ebx, cpu.edx, cpu.ecx] == [*b"Auth", *b"enti", *b"cAMD"].map(u32::from_le_bytes);
        let family = (features.eax >> 8) & 15;
        if features.ecx & (1 << 30) == 0
            || (amd && (family != 15 || (features.eax >> 20) & 255 < 8))
        {
            return None;
        }
        let word = || {
            let mut value = 0;
            // SAFETY: CPUID above confirms RDRAND on this guest CPU.
            (0..10)
                .find(|_| unsafe { _rdrand64_step(&mut value) } == 1)
                .map(|_| value)
        };
        // AD13 health check, including the all-ones failure mode.
        let mut previous = u64::MAX;
        let mut repeats = 0;
        for _ in 0..8 {
            let next = word()?;
            repeats += u8::from(next == previous);
            previous = next;
        }
        if repeats > 2 {
            return None;
        }
        for chunk in bytes.chunks_mut(8) {
            chunk.copy_from_slice(&word()?.to_le_bytes()[..chunk.len()]);
        }
        Some(())
    }
    fn note(&mut self, text: &[u8]) {
        debug(text);
        self.output(2, &[text, b"\n"].concat());
    }
}

fn note(text: &[u8]) {
    Guest::default().note(text);
}

/// A module and its arguments.
type Cmd = (Vec<u8>, Vec<Vec<u8>>);

/// The mounts, the environment and the modules of the arguments.
fn parse(project: &[u8]) -> Option<(Vec<(Vec<u8>, Src)>, Vec<Vec<u8>>, Vec<Cmd>)> {
    let mut a = args().skip(1);
    let (mut maps, mut env, mut cmds): (Vec<_>, Vec<_>, Vec<Cmd>) = Default::default();
    while let Some(x) = a.next() {
        match x {
            b"--map" if cmds.is_empty() => {
                let m = a.next()?;
                let i = m.iter().position(|&c| c == b'=')?;
                let (g, s) = (&m[..i], &m[i + 1..]);
                let src = match s {
                    b"L:" => Src::Sdk(Vec::new()),
                    _ if s.starts_with(b"L:/") => Src::Sdk(s[3..].to_vec()),
                    b"." => Src::Project(project.to_vec()),
                    _ => Src::Project(s.to_vec()),
                };
                maps.push((g.to_vec(), src));
            }
            b"--env" if cmds.is_empty() => env.push(a.next()?.to_vec()),
            b"--then" => cmds.push((a.next()?.to_vec(), Vec::new())),
            _ if cmds.is_empty() => cmds.push((x.to_vec(), Vec::new())),
            _ => cmds.last_mut()?.1.push(x.to_vec()),
        }
    }
    (!cmds.is_empty()).then_some((maps, env, cmds))
}

/// All of the open file `h`.
fn read_module(h: u64) -> Result<Vec<u8>, i64> {
    let mut out = Vec::new();
    let mut buf = alloc::vec![0u8; 64 << 10];
    loop {
        match read_at(h, out.len() as u64, &mut buf) {
            0 => return Ok(out),
            n if n < 0 => return Err(n),
            n => out.extend_from_slice(&buf[..n as usize]),
        }
    }
}

fn run() -> u32 {
    // The current directory `app_launch` gives is `/<project>`.
    let project = cwd().and_then(|d| d.strip_prefix(b"/")).unwrap_or_default();
    let packaged = block().handles[3]; // klib::sys::MODULE
    let mut args = args();
    let own = args.next();
    let single = packaged != 0 || args.next() == Some(&b"run"[..]);
    let sys = Box::new(Guest::default());
    let (runtime, env, cmds) = if single {
        // The launcher gives a package no arguments; `Wasi::project` then refuses the start.
        let module = if packaged != 0 {
            Some(own.unwrap_or_default())
        } else {
            args.next()
        };
        let Some(module) = module else {
            note(b"usage: wasi run MODULE [ARG...]");
            return FAILED;
        };
        let cmd: Cmd = (module.to_vec(), args.map(<[u8]>::to_vec).collect());
        (Wasi::project(sys, project), Vec::new(), alloc::vec![cmd])
    } else if let Some((maps, env, cmds)) = parse(project) {
        (Wasi::new(sys, maps), env, cmds)
    } else {
        note(b"wasirt: usage: wasi [--map GUEST=SRC]... [--env N=V]... MODULE ARG... [--then MODULE ARG...]...");
        return FAILED;
    };
    let mut w = match runtime {
        Ok(w) => w,
        Err(e) => {
            note(&[b"wasirt: ", e.as_bytes()].concat());
            return FAILED;
        }
    };
    let mut status = 0;
    for (module, rest) in cmds {
        let file = module.rsplit(|&c| c == b'/').next().unwrap_or_default();
        let name = file.strip_suffix(b".wasm").unwrap_or(file);
        let argv0 = if single {
            module.clone()
        } else {
            name.to_vec()
        };
        let start = clock_time().unwrap_or(0);
        let loaded = if packaged != 0 {
            let r = read_module(packaged);
            close(packaged);
            r.map_err(|e| alloc::format!("installed module: {}", wasirt::error_name(e)))
        } else {
            w.load(&module)
        };
        let wasm = match loaded {
            Ok(b) => b,
            Err(e) => {
                note(&[b"wasirt: ", e.as_bytes()].concat());
                return FAILED;
            }
        };
        let mut argv = alloc::vec![argv0];
        argv.extend(rest);
        let r;
        (w, r) = w.run(wasm, argv, env.clone());
        let secs = clock_time().unwrap_or(0).saturating_sub(start);
        let done = alloc::format!(" after {secs} s");
        status = match r {
            Ok(s) if single => return s as u32,
            Ok(s) => {
                let line = alloc::format!(": exit {s}{done}");
                note(&[b"wasirt: ", name, line.as_bytes()].concat());
                s as u32
            }
            Err(e) => {
                note(&[b"wasirt: ", name, b": ", e.as_bytes(), done.as_bytes()].concat());
                FAILED
            }
        };
        if status != 0 {
            break;
        }
    }
    status
}

static mut STATUS: u32 = FAILED;

extern "sysv64" fn entry() {
    // SAFETY: one thread; `main` reads it after this returns.
    unsafe { STATUS = run() };
}

fn main() -> u32 {
    let base = sc(10, STACK as u64, 0, 0, 0);
    if base < 0 {
        note(b"wasirt: no memory for the stack");
        return FAILED;
    }
    let top = base as usize + STACK;
    // SAFETY: `top` is the 16-byte aligned end of a fresh region of `STACK` bytes that nothing
    // else uses. The old stack pointer is kept on the new stack and restored after `entry`,
    // which follows the sysv64 convention (the clobbers).
    unsafe {
        core::arch::asm!(
            "mov rax, rsp",
            "mov rsp, {top}",
            "push rax",
            "sub rsp, 8",
            "call {f}",
            "add rsp, 8",
            "pop rsp",
            top = in(reg) top,
            f = in(reg) entry as extern "sysv64" fn(),
            // An early output: neither input is placed in `rax`.
            out("rax") _,
            clobber_abi("sysv64"),
        );
        STATUS
    }
}
