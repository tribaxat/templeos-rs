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
    let iommu = iommu();
    nvme_driver();
    sound_driver();
    input_driver(iommu);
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

/// Whether the build has the IOMMU code, `cfg(iommu)`: every debug build, and the release build
/// of the look-only preview (#808), whose one driver is USB behind an AMD unit. `cfg(amd_iommu)`
/// picks that unit over VT-d (#855). A release build that asks for another driver beside it
/// fails, because no test covers the two together.
fn iommu() -> bool {
    println!("cargo:rustc-check-cfg=cfg(iommu)");
    println!("cargo:rustc-check-cfg=cfg(amd_iommu)");
    let others = [
        "KERNEL_NVME",
        "KERNEL_AHCI",
        "KERNEL_HDA",
        "KERNEL_NIC",
        "KERNEL_NET",
    ];
    for v in ["KERNEL_USB", "KERNEL_IOMMU", "KERNEL_IOMMU_UNIT"]
        .iter()
        .chain(&others)
    {
        println!("cargo:rerun-if-env-changed={v}");
    }
    let is = |v: &str, want: &str| std::env::var(v).as_deref() == Ok(want);
    let amd = is("KERNEL_IOMMU_UNIT", "amd");
    let debug = is("PROFILE", "debug");
    let preview = !debug && amd && is("KERNEL_USB", "qemu") && is("KERNEL_IOMMU", "qemu");
    if preview && others.iter().any(|v| is(v, "qemu")) {
        println!("cargo:warning=a release build confines USB alone: unset {others:?}");
        std::process::exit(1);
    }
    if debug || preview {
        println!("cargo:rustc-cfg=iommu");
        if amd {
            println!("cargo:rustc-cfg=amd_iommu");
        }
    }
    debug || preview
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
    driver(
        "nvme",
        [
            "tools/sdk/tos.rs",
            "klib/src/nvme.rs",
            "klib/src/nvmedrv.rs",
            "klib/src/blkchan.rs",
        ],
    );
    println!("cargo:rustc-cfg=nvme_driver");
}

/// The start-up sound: a debug build with `KERNEL_HDA=qemu` and `KERNEL_IOMMU=qemu` holds the
/// driver process `tools/drivers/sound.rs` and its recording (`proc::sound`).
fn sound_driver() {
    println!("cargo:rustc-check-cfg=cfg(sound_driver)");
    let qemu = |v: &str| std::env::var(v).as_deref() == Ok("qemu");
    // `nvme_driver` watches the variables.
    if std::env::var("PROFILE").as_deref() == Ok("debug")
        && qemu("KERNEL_HDA")
        && qemu("KERNEL_IOMMU")
    {
        driver(
            "sound",
            [
                "tools/sdk/tos.rs",
                "tools/drivers/hda.rs",
                "docs/art/Ascension.wav",
            ],
        );
        println!("cargo:rustc-cfg=sound_driver");
    }
}

/// #761: a build that may drive USB (`usb::admitted_build`) works out keyboard and mouse
/// reports in the process `tools/drivers/input.rs` (`proc::input`).
fn input_driver(iommu: bool) {
    println!("cargo:rustc-check-cfg=cfg(input_driver)");
    if iommu && std::env::var("KERNEL_USB").as_deref() == Ok("qemu") {
        driver(
            "input",
            [
                "tools/sdk/tos.rs",
                "klib/src/hidchan.rs",
                "klib/src/hid.rs",
                "klib/src/usb.rs",
                "klib/src/usb", // cargo watches the whole directory
                "klib/src/dma.rs",
                "klib/src/pci.rs",
            ],
        );
        println!("cargo:rustc-cfg=input_driver");
    }
}

/// Builds the driver process `tools/drivers/<name>.rs`, which includes `files`, as
/// `OUT_DIR/<name>.elf`; ends the build when it does not compile.
fn driver<const N: usize>(name: &str, files: [&str; N]) {
    let dir = std::env::var("CARGO_MANIFEST_DIR").unwrap_or_default();
    let root = std::path::Path::new(&dir).join("..");
    let src = format!("tools/drivers/{name}.rs");
    for f in [src.as_str()].into_iter().chain(files) {
        println!("cargo:rerun-if-changed={}", root.join(f).display());
    }
    let out = std::path::Path::new(&std::env::var("OUT_DIR").unwrap_or_default())
        .join(format!("{name}.elf"));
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
    // From the root, so that no path of this machine gets into a release image.
    let built = std::process::Command::new(rustc)
        .current_dir(&root)
        .args(["--edition", "2024", "--target", "x86_64-unknown-none"])
        .args(flags.iter().flat_map(|f| ["-C", f]))
        .arg("-o")
        .arg(&out)
        .arg(&src)
        .env_remove("CARGO_ENCODED_RUSTFLAGS")
        .status()
        .is_ok_and(|s| s.success());
    if !built {
        println!("cargo:warning=the driver image tools/drivers/{name}.rs does not build");
        std::process::exit(1);
    }
}
