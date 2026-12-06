//! `hcbindgen <extracted-root> <header>...`: prints Rust for the classes and constants
//! of HolyC headers, read in order as one compile. Example:
//! `cargo run -p hcbindgen -- extracted/TempleOS /Kernel/KernelA.HH > out.rs`
use std::path::Path;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [root, headers @ ..] = &args[..] else {
        eprintln!("usage: hcbindgen <extracted-root> <header>...");
        std::process::exit(2);
    };
    let mut p = hcbindgen::parser(Path::new(root));
    for h in headers {
        if let Err(e) = p.file(h) {
            eprintln!("{}:{}: {}", e.file, e.line, e.msg);
            std::process::exit(1);
        }
    }
    print!("{}", hcbindgen::generate(&mut p, &headers.join(" ")));
}
