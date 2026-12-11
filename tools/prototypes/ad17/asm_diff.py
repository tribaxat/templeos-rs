"""Differential test of patch 0001's in-process assembler (cg_clif `wasi_as.rs`) against GNU as.
T1 probe, docs/AD17-Route-Probe.md. Runs inside the templeos-build WSL distribution.

Usage: python3 -I asm_diff.py [path/to/wasi_as.rs]
       (default: /work/rust/compiler/rustc_codegen_cranelift/src/wasi_as.rs)

Writes one function holding every form the encoder accepts: push and pop of the 16 registers,
mov between every pair of 64-bit registers, mov to and from [base+disp] for every base, every
register and the displacements below (none, 0, 1, 0x7f, 0x80, 0xff, 0x1000, 0x7fffffff), and
the 9 plain instructions. Assembles it with the encoder (a small cargo harness, `object` 0.40)
and with GNU as, and compares the bytes of the function's section, which must be identical.
The objects themselves differ in section alignment and empty sections; only .text is compared.
Then checks that forms outside the subset are refused. Exit 1 on any difference.
"""
import os
import subprocess
import sys

REGS = ['rax', 'rcx', 'rdx', 'rbx', 'rsp', 'rbp', 'rsi', 'rdi'] + [f'r{i}' for i in range(8, 16)]
DISPS = [None, '0x0', '0x1', '0x7f', '0x80', '0xff', '0x1000', '0x7fffffff']
PLAIN = ['syscall', 'ud2', 'ret', 'hlt', 'int3', 'nop', 'pause', 'cli', 'sti']
REFUSED = ['lea rax, [rbx+8]', 'mov eax, [rbx+0x8]', 'mov [rbx+0x8], al', 'mov al, [rbx]',
           'call rax', 'div rcx', 'pushfq', 'mov rax, 1', 'jmp 2b', 'in al, dx']
WORK = '/work/asm_diff'
HARNESS = '''#[path = "%s"]
mod wasi_as;
fn main() {
    let a: Vec<String> = std::env::args().collect();
    let text = std::fs::read_to_string(&a[1]).unwrap();
    match a[2].as_str() {
        "refuse" => std::process::exit(if wasi_as::assemble_bytes(&text).is_err() { 0 } else { 1 }),
        out => wasi_as::assemble(&text, std::path::Path::new(out)).unwrap(),
    }
}
'''


def body():
    lines = []
    for r in REGS:
        lines += [f'push {r}', f'pop {r}']
    for d in REGS:
        for s in REGS:
            lines.append(f'mov {d},{s}')
    for b in REGS:
        for r in REGS:
            for disp in DISPS:
                m = f'[{b}]' if disp is None else f'[{b}+{disp}]'
                lines += [f'mov {m}, {r}', f'mov {r}, {m}']
    return lines + PLAIN


def wrap(lines):
    return ('.globl f\n.type f,@function\n.section .text.f,"ax",@progbits\nf:\n.intel_syntax noprefix\n'
            + ''.join(f'    {x}\n' for x in lines) + '.att_syntax\n.size f, .-f\n.text\n')


def run(*cmd):
    return subprocess.run(cmd, check=True, cwd=WORK, capture_output=True)


def main():
    src = os.path.abspath(sys.argv[1] if len(sys.argv) > 1 else
                          '/work/rust/compiler/rustc_codegen_cranelift/src/wasi_as.rs')
    os.makedirs(f'{WORK}/src', exist_ok=True)
    with open(f'{WORK}/Cargo.toml', 'w', newline='\n') as f:
        f.write('[package]\nname = "asm_diff"\nversion = "0.1.0"\nedition = "2024"\n[dependencies]\n'
                'object = { version = "=0.40.0", default-features = false, features = ["std", "write"] }\n')
    with open(f'{WORK}/src/main.rs', 'w', newline='\n') as f:
        f.write(HARNESS % src)
    lines = body()
    with open(f'{WORK}/all.s', 'w', newline='\n') as f:
        f.write(wrap(lines))
    cargo = os.path.expanduser('~/.cargo/bin/cargo')
    run(cargo, '+nightly-2026-10-19', 'build', '-q', '--release')
    run('target/release/asm_diff', 'all.s', 'mine.o')
    run('as', 'all.s', '-o', 'gnu.o')
    for o in ('mine', 'gnu'):
        run('objcopy', '-O', 'binary', '--only-section=.text.f', f'{o}.o', f'{o}.bin')
    mine, gnu = (open(f'{WORK}/{o}.bin', 'rb').read() for o in ('mine', 'gnu'))
    ok = mine == gnu and len(gnu) > 0
    print(f'{len(lines)} instructions, {len(gnu)} bytes: .text {"identical" if ok else "DIFFERS"}')
    for bad in REFUSED:
        with open(f'{WORK}/bad.s', 'w', newline='\n') as f:
            f.write(wrap([bad]))
        refused = subprocess.run([f'{WORK}/target/release/asm_diff', 'bad.s', 'refuse'], cwd=WORK).returncode == 0
        print(f'refuse `{bad}`: {"ok" if refused else "ACCEPTED"}')
        ok &= refused
    return 0 if ok else 1


if __name__ == '__main__':
    sys.exit(main())
