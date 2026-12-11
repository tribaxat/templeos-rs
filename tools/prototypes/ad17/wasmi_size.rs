//! AD17 T3 (docs/AD17-Runtime.md): how large Wasmi is in a guest image. Built by
//! `runtime.sh size` for x86_64-unknown-none with the D15 flags, as a static PIE, with
//! wasmi 2.0.5 `default-features = false, features = ["validate", "simd"]` (no_std + alloc; a
//! guest validates the module it loads, and rustc.wasm uses SIMD128). It only links: the allocator
//! returns null and nothing here is run. The WASI calls a guest runtime would add are not in it.
#![no_std]
#![no_main]
extern crate alloc;

use core::alloc::{GlobalAlloc, Layout};

struct NoAlloc;
static mut HEAP: usize = 0;
// SAFETY: never run. The volatile read keeps the result unknown to the optimiser; a
// constant null would let it treat every allocation as failed and drop the code after it.
unsafe impl GlobalAlloc for NoAlloc {
    unsafe fn alloc(&self, _: Layout) -> *mut u8 {
        unsafe { core::ptr::read_volatile(&raw const HEAP) as *mut u8 }
    }
    unsafe fn dealloc(&self, _: *mut u8, _: Layout) {}
}
#[global_allocator]
static A: NoAlloc = NoAlloc;

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    loop {}
}

/// Parses, instantiates and starts a module, so the whole interpreter is linked in.
#[unsafe(no_mangle)]
pub extern "C" fn _start(p: *const u8, n: usize) -> ! {
    // SAFETY: never run; the arguments only keep the module bytes opaque to the optimiser.
    let wasm = unsafe { core::slice::from_raw_parts(p, n) };
    let engine = wasmi::Engine::default();
    if let Ok(m) = wasmi::Module::new(&engine, wasm) {
        let mut store = wasmi::Store::new(&engine, ());
        let linker = wasmi::Linker::<()>::new(&engine);
        if let Ok(i) = linker.instantiate_and_start(&mut store, &m) {
            if let Ok(f) = i.get_typed_func::<(), ()>(&store, "_start") {
                let _ = f.call(&mut store, ());
            }
        }
    }
    loop {}
}
