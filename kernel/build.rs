//! Links the kernel with a preferred base of 256 MB. The firmware loads a PE image at its
//! preferred base when that memory is free; lld's default, 0x140000000, lies above 4 GB on
//! machines with more than 5 GB, too far from the code pool below 2 GB (`mem::init`).
/// It also writes `target/kernel.map`, which names the function a fault dump's `rip` lies in.
fn main() {
    println!("cargo:rustc-check-cfg=cfg(x4_publication_test)");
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
    nvme_driver();
    println!("cargo:rustc-link-arg-bins=/BASE:0x10000000");
    println!("cargo:rerun-if-env-changed=KERNEL_PRIVATE_MAP");
    if std::env::var("KERNEL_PRIVATE_MAP").as_deref() == Ok("1") {
        // mkrelease builds in a disposable Cargo tree, including this build script's output.
        let dir = std::env::var("OUT_DIR").expect("Cargo build script output directory");
        println!("cargo:rustc-link-arg-bins=/MAP:{dir}/kernel.map");
    } else {
        let dir = std::env::var("CARGO_MANIFEST_DIR").unwrap_or_default();
        println!("cargo:rustc-link-arg-bins=/MAP:{dir}/../target/kernel.map");
    }
}

/// #767: a debug build with `KERNEL_NVME=qemu` and `KERNEL_IOMMU=qemu` runs the modern
/// profile's NVMe driver as a process. Its image, `tools/drivers/nvme.rs`, is built here as a
/// static PIE for x86_64-unknown-none and included by `proc::storage` (`cfg(nvme_driver)`).
fn nvme_driver() {
    println!("cargo:rustc-check-cfg=cfg(nvme_driver)");
    for v in ["KERNEL_NVME", "KERNEL_IOMMU", "KERNEL_HDA", "KERNEL_NIC"] {
        println!("cargo:rerun-if-env-changed={v}");
    }
    let qemu = |v: &str| std::env::var(v).as_deref() == Ok("qemu");
    if std::env::var("PROFILE").as_deref() != Ok("debug")
        || !qemu("KERNEL_NVME")
        || !qemu("KERNEL_IOMMU")
    {
        return;
    }
    // `proc::device` grants one device per build: an HD Audio or NIC grant build keeps the
    // kernel's NVMe driver, as before #767.
    if qemu("KERNEL_HDA") || qemu("KERNEL_NIC") {
        println!(
            "cargo:warning=KERNEL_HDA or KERNEL_NIC grants its device: NVMe stays a kernel driver"
        );
        return;
    }
    let dir = std::env::var("CARGO_MANIFEST_DIR").unwrap_or_default();
    let root = std::path::Path::new(&dir).join("..");
    let src = root.join("tools/drivers/nvme.rs");
    for f in [
        "tools/drivers/nvme.rs",
        "tools/sdk/tos.rs",
        "klib/src/nvme.rs",
        "klib/src/nvmedrv.rs",
        "klib/src/blkchan.rs",
    ] {
        println!("cargo:rerun-if-changed={}", root.join(f).display());
    }
    let out = std::path::Path::new(&std::env::var("OUT_DIR").unwrap_or_default()).join("nvme.elf");
    let rustc = std::env::var("RUSTC").unwrap_or_else(|_| "rustc".into());
    // As test_ad24_nic.py builds its driver fixture, stripped.
    let flags = [
        "code-model=small",
        "relocation-model=pie",
        "panic=abort",
        "opt-level=2",
        "strip=symbols",
        "link-arg=--entry=_start",
        "link-arg=--no-dynamic-linker",
        "link-arg=-pie",
    ];
    let built = std::process::Command::new(rustc)
        .args(["--edition", "2024", "--target", "x86_64-unknown-none"])
        .args(flags.iter().flat_map(|f| ["-C", f]))
        .arg("-o")
        .arg(&out)
        .arg(&src)
        .env_remove("CARGO_ENCODED_RUSTFLAGS")
        .status()
        .is_ok_and(|s| s.success());
    if !built {
        println!("cargo:warning=the NVMe driver image tools/drivers/nvme.rs does not build");
        std::process::exit(1);
    }
    println!("cargo:rustc-cfg=nvme_driver");
}
