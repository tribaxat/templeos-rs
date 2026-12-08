//! Candidate B build of the AD5 prototype: `app.rs` linked as a PE32+ image for the installed
//! `x86_64-unknown-uefi` target with the entry `proto_main`. Build and inspection evidence only:
//! no loader exists and the image has never been booted. Not a selected target or ABI.
#![no_std]
#![no_main]

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    loop {}
}

/// Entry point a future loader would call with its service table.
#[unsafe(no_mangle)]
pub extern "C" fn proto_main(svc: *const app::Svc) -> i32 {
    // SAFETY: the caller passes a valid table or NULL; NULL is rejected here.
    let Some(svc) = (unsafe { svc.as_ref() }) else {
        return app::BAD_SVC;
    };
    (svc.exit)(app::run(svc))
}
