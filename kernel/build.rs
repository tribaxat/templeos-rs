//! Links the kernel with a preferred base of 256 MB. The firmware loads a PE image at its
//! preferred base when that memory is free; lld's default, 0x140000000, lies above 4 GB on
//! machines with more than 5 GB, too far from the code pool below 2 GB (`mem::init`).
/// It also writes `target/kernel.map`, which names the function a fault dump's `rip` lies in.
fn main() {
    println!("cargo:rustc-check-cfg=cfg(dev_debugkey_trace)");
    if std::env::var("PROFILE").as_deref() == Ok("debug")
        && std::env::var_os("CARGO_FEATURE_DEV_DEBUGKEY_TRACE").is_some()
    {
        println!("cargo:rustc-cfg=dev_debugkey_trace");
    }
    println!("cargo:rustc-check-cfg=cfg(dev_guest_events)");
    if std::env::var("PROFILE").as_deref() == Ok("debug")
        && std::env::var_os("CARGO_FEATURE_DEV_GUEST_EVENTS").is_some()
    {
        println!("cargo:rustc-cfg=dev_guest_events");
    }
    println!("cargo:rustc-link-arg-bins=/BASE:0x10000000");
    let dir = std::env::var("CARGO_MANIFEST_DIR").unwrap_or_default();
    println!("cargo:rustc-link-arg-bins=/MAP:{dir}/../target/kernel.map");
}
