"""Check the linked kernel's copied AP span without a VM.

Run after cargo build -p kernel --target x86_64-unknown-uefi:
    py -I tools/scripts/test_ap_trampoline.py
Uses only the built PE image and its linker map; no original/firmware assets.
"""
import pathlib
import struct

root = pathlib.Path(__file__).resolve().parents[2] / 'target'
data = (root / 'x86_64-unknown-uefi/debug/kernel.efi').read_bytes()


def u16(at):
    return struct.unpack_from('<H', data, at)[0]


def u32(at):
    return struct.unpack_from('<I', data, at)[0]


def u64(at):
    return struct.unpack_from('<Q', data, at)[0]


nt = u32(0x3c)
opt = nt + 24
assert u16(opt) == 0x20b
base = u64(opt + 24)
sections = nt + 24 + u16(nt + 20)


def offset(rva):
    for i in range(u16(nt + 6)):
        s = sections + 40 * i
        address, size, file_at = u32(s + 12), u32(s + 16), u32(s + 20)
        if address <= rva < address + size:
            return file_at + rva - address
    raise AssertionError(f'unbacked RVA {rva:x}')


symbols = {}
for line in (root / 'kernel.map').read_text().splitlines():
    fields = line.split()
    if len(fields) > 2 and fields[1].startswith('ap_trampoline_'):
        symbols[fields[1]] = int(fields[2], 16)
start, end = symbols['ap_trampoline_start'], symbols['ap_trampoline_end']
code = data[offset(start - base):offset(end - base)]
assert 0 < len(code) == end - start <= 4096
for name, selector in (('jump32', 8), ('jump64', 16)):
    at = symbols['ap_trampoline_' + name] - start
    assert code[at - 1] == 0xea
    assert code[at:at + 4] == bytes(4)
    assert code[at + 4:at + 6] == selector.to_bytes(2, 'little')
gdt_base = symbols['ap_trampoline_gdt_base'] - start
assert code[gdt_base:gdt_base + 4] == bytes(4)
params = symbols['ap_trampoline_params'] - start
assert code[params:params + 56] == bytes(56)
gdtr = symbols['ap_trampoline_gdt_pointer'] - start
assert bytes.fromhex('0f0116') + gdtr.to_bytes(2, 'little') in code[:64]
assert bytes.fromhex('8b85') + params.to_bytes(4, 'little') in code[:192]
reloc_rva, reloc_size = u32(opt + 112 + 5 * 8), u32(opt + 116 + 5 * 8)
if reloc_size:
    at, limit = offset(reloc_rva), offset(reloc_rva) + reloc_size
    while at < limit:
        page, block_size = u32(at), u32(at + 4)
        assert block_size >= 8 and at + block_size <= limit
        for p in range(at + 8, at + block_size, 2):
            entry = u16(p)
            if entry >> 12:
                assert not start <= base + page + (entry & 4095) < end
        at += block_size
print(f'AP trampoline: {len(code)} bytes, fixups in bounds, expected 16/32-bit operands, no PE relocations in copied span')
