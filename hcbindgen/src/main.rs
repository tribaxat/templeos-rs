//! `hcbindgen <extracted-root> <header>...`: prints Rust for the classes and constants
//! of HolyC headers, read in order as one compile. Example:
//! `cargo run -p hcbindgen -- extracted/TempleOS /Kernel/KernelA.HH > out.rs`
//!
//! `hcbindgen exports <extracted-root> <names-file>`: prints the kernel's export table
//! for the functions and globals the file names, one per line; `#` starts a comment.
use std::path::Path;

fn fail(msg: String) -> ! {
    eprintln!("{msg}");
    std::process::exit(1)
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let [cmd, root, list] = &args[..]
        && cmd == "exports"
    {
        let text = std::fs::read_to_string(list).unwrap_or_else(|e| fail(format!("{list}: {e}")));
        let names = hcbindgen::export_names(&text);
        match hcbindgen::exports(Path::new(root), &names) {
            Ok(code) => print!("{code}"),
            Err(e) => fail(e),
        }
        return;
    }
    let [root, headers @ ..] = &args[..] else {
        eprintln!("usage: hcbindgen <extracted-root> <header>...");
        std::process::exit(2);
    };
    let mut p = hcbindgen::parser(Path::new(root));
    for h in headers {
        if let Err(e) = p.file(h) {
            fail(format!("{}:{}: {}", e.file, e.line, e.msg));
        }
    }
    print!("{}", hcbindgen::generate(&mut p, &headers.join(" ")));
}
