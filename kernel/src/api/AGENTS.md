# HolyC ABI and callbacks

Apply these rules to both sides of the boundary, including changes outside this directory. Read the original headers and [binding rules](../../../hcbindgen/AGENTS.md).

- Kernel functions listed in `KernelB.HH` and `KernelC.HH` are called with the HolyC convention: all arguments on the stack, callee pops. Expose them through generated wrappers, not hand-written ones: add the name to `kernel/exports.txt`, write the function in `kernel/src/api` with the header's name and arguments, and run `sh tools/scripts/gen.sh`.
- A Rust function that HolyC code calls, and that calls back into HolyC or can throw, holds no owned value (`Vec`, `Box`, `String`) across that call: a throw drops the Rust frames without running destructors. Calls into HolyC include `MAlloc` (the HeapLog hook) and `PutS` (the key devices). Give such a value to `job::holding`, which drops it before throwing on (`strs::new_vec` and `strs::puts_vec` wrap the two common cases), or build it in HolyC's heap. This rule was broken several times (`cmp.rs`, `LexExtStr`, #174); before a commit, check every new or changed `api/*` function that calls back into HolyC for such values.
- HolyC code can read and write any memory. Do not rely on Rust invariants holding across a call into HolyC.
- Pointers from HolyC may be NULL, unaligned or overlapping. Do not pass them to `ptr::copy`, `slice::from_raw_parts` or other functions whose contract excludes that; `MemCpy` and `MemSet` use `rep movsb` and `rep stosb` for this reason. An address HolyC asks the kernel to read (debugger, unassembler) is checked and throws `'BadAddr'` instead of faulting in Rust.

[Claude import](CLAUDE.md)
