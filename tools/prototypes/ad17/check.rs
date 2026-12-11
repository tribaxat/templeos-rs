//! Runs `klib::elf::check_app` over each image named on the command line and prints its
//! verdict and segments. Built by `probe.py` against the workspace's host `klib`.
use std::process::ExitCode;

fn main() -> ExitCode {
    let mut ok = true;
    for path in std::env::args().skip(1) {
        let data = std::fs::read(&path).expect("read image");
        match klib::elf::check_app(&data) {
            Ok(_) => {
                print!("{path}: check_app ok, {} bytes;", data.len());
                for (addr, size, x, w) in klib::elf::segments(&data).expect("checked image") {
                    print!(" {addr:#x}+{size:#x}{}{}", if x { " x" } else { "" }, if w { " w" } else { "" });
                }
                println!();
            }
            Err(e) => {
                println!("{path}: check_app refused: {e}");
                ok = false;
            }
        }
    }
    if ok { ExitCode::SUCCESS } else { ExitCode::FAILURE }
}
