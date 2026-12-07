//! Links the kernel with a preferred base of 256 MB. The firmware loads a PE image at its
//! preferred base when that memory is free; lld's default, 0x140000000, lies above 4 GB on
//! machines with more than 5 GB, too far from the code pool below 2 GB (`mem::init`).
fn main() {
    println!("cargo:rustc-link-arg-bins=/BASE:0x10000000");
}
