//! AD17 T3 (docs/AD17-Runtime.md): how large Wasmtime's runtime with the Pulley interpreter
//! is in a guest image. Built by `runtime.sh size` for x86_64-unknown-none with the D15
//! flags, as a static PIE, with wasmtime 50.0.2 `default-features = false, features =
//! ["runtime", "pulley"]` (no_std + alloc, no Cranelift: modules are precompiled on the build
//! host). It only links: nothing here is run. The platform functions Wasmtime asks of a
//! no_std embedder are stubs below; the WASI calls a guest runtime would add are not in it.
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

// The no_std platform interface (wasmtime-platform.h): one thread-local pointer.
#[unsafe(no_mangle)]
pub extern "C" fn wasmtime_tls_get() -> *mut u8 {
    core::ptr::null_mut()
}
#[unsafe(no_mangle)]
pub extern "C" fn wasmtime_tls_set(_: *mut u8) {}

/// Loads a precompiled module, instantiates it and calls `_start`.
#[unsafe(no_mangle)]
pub extern "C" fn _start(p: *const u8, n: usize) -> ! {
    // SAFETY: never run; the arguments only keep the module bytes opaque to the optimiser.
    let bytes = unsafe { core::slice::from_raw_parts(p, n) };
    let mut config = wasmtime::Config::new();
    // Without this an x86-64 build expects native code and links no interpreter loop.
    let _ = config.target("pulley64");
    if let Ok(engine) = wasmtime::Engine::new(&config) {
        // SAFETY: never run; a real runtime would check the module's origin first.
        if let Ok(m) = unsafe { wasmtime::Module::deserialize(&engine, bytes) } {
            let mut store = wasmtime::Store::new(&engine, ());
            let linker = wasmtime::Linker::<()>::new(&engine);
            if let Ok(i) = linker.instantiate(&mut store, &m) {
                if let Ok(f) = i.get_typed_func::<(), ()>(&mut store, "_start") {
                    let _ = f.call(&mut store, ());
                }
            }
        }
    }
    loop {}
}
