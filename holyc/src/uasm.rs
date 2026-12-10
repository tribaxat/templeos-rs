//! The unassembler of Compiler/UAsm.HC on the opcode tables of `Syms::load_opcodes`.
//! [`Tables::ui`] decodes one instruction and gives the text that `Ui` prints with
//! `just_ins` set. The kernel's `Ui` adds the address and byte columns and names the
//! target of a branch.
use crate::asm::SIZE_MASK;
use crate::sym::{self, Inst, Syms};
use alloc::format;
use alloc::vec::Vec;

// `ARGT_*`, Kernel/KernelA.HH:1889-1946.
const NONE: u8 = 0;
const REL8: u8 = 1;
const REL16: u8 = 2;
const REL32: u8 = 3;
const IMM8: u8 = 4;
const IMM16: u8 = 5;
const IMM32: u8 = 6;
const IMM64: u8 = 7;
const UIMM8: u8 = 8;
const UIMM16: u8 = 9;
const UIMM32: u8 = 10;
const UIMM64: u8 = 11;
const R8: u8 = 12;
const R64: u8 = 15;
const RM8: u8 = 16;
const RM64: u8 = 19;
const M8: u8 = 20;
const M64: u8 = 23;
const MOFFS8: u8 = 28;
const MOFFS64: u8 = 31;
const AL: u8 = 32;
const DX: u8 = 37;
const SREG: u8 = 39;
const SS: u8 = 40;
const ST0: u8 = 46;
const STI: u8 = 47;
const SV_STI_LIKE: u8 = 10;

// The masks of `UAsmHashLoad` (UAsm.HC:205-209).
const INS64_MASK: u64 = SIZE_MASK[8] | 1 << ST0 | 1 << STI;
const SIGNED_MASK: u64 =
    1 << REL8 | 1 << REL16 | 1 << REL32 | 1 << IMM8 | 1 << IMM16 | 1 << IMM32 | 1 << IMM64;
const MEM_MASK: u64 = 1 << M8 | 1 << (M8 + 1) | 1 << (M8 + 2) | 1 << M64;

// The lists of Compiler/CInit.HC:214-234, as `DefineSub` reads them.
const U8_REGS: &[u8] =
    b"AL\0CL\0DL\0BL\0AH\0CH\0DH\0BH\0R8u8\0R9u8\0R10u8\0R11u8\0R12u8\0R13u8\0R14u8\0R15u8\0\0";
const U8_REX_REGS: &[u8] = b"AL\0CL\0DL\0BL\0RSPu8\0RBPu8\0RSIu8\0RDIu8\0R8u8\0R9u8\0R10u8\0R11u8\0R12u8\0R13u8\0R14u8\0R15u8\0\0";
const U16_REGS: &[u8] = b"AX\0CX\0DX\0BX\0SP\0BP\0SI\0DI\0R8u16\0R9u16\0R10u16\0R11u16\0R12u16\0R13u16\0R14u16\0R15u16\0\0";
const U32_REGS: &[u8] = b"EAX\0ECX\0EDX\0EBX\0ESP\0EBP\0ESI\0EDI\0R8u32\0R9u32\0R10u32\0R11u32\0R12u32\0R13u32\0R14u32\0R15u32\0\0";
const U64_REGS: &[u8] =
    b"RAX\0RCX\0RDX\0RBX\0RSP\0RBP\0RSI\0RDI\0R8\0R9\0R10\0R11\0R12\0R13\0R14\0R15\0\0";
const SEG_REGS: &[u8] = b"ES\0CS\0SS\0DS\0FS\0GS\0\0";
const FSTK_REGS: &[u8] = b"ST0\0ST1\0ST2\0ST3\0ST4\0ST5\0ST6\0ST7\0\0";
/// The fixed registers by `ARGT_* - ARGT_AL` (UAsm.HC:574). The source writes the two
/// unused entries with the shifted space, which the lexer turns into a space.
const FIXED_REGS: &[u8] = b"AL\0AX\0EAX\0RAX\0CL\0DX\0 \0 \0SS\0DS\0ES\0FS\0GS\0CS\0ST0\0\0";

/// Entry `i` of a list, or nothing past its end (`LstSub` and `DefineSub`).
fn sub(lst: &[u8], i: i64) -> &[u8] {
    let mut entries = lst.split(|&c| c == 0).take_while(|e| !e.is_empty());
    usize::try_from(i)
        .ok()
        .and_then(|i| entries.nth(i))
        .unwrap_or_default()
}

fn bit(mask: u64, arg: u8) -> bool {
    arg < 64 && mask >> arg & 1 != 0
}

fn is_imm(arg: u8) -> bool {
    (IMM8..=UIMM64).contains(&arg)
}

/// The register list for an operand of `size` bits.
fn regs(size: u8, rex: bool) -> Option<&'static [u8]> {
    match size {
        8 if rex => Some(U8_REX_REGS),
        8 => Some(U8_REGS),
        16 => Some(U16_REGS),
        32 => Some(U32_REGS),
        64 => Some(U64_REGS),
        _ => None,
    }
}

/// The operand size in bits of an argument type (`size1`, AsmInit.HC:120-129).
fn size(arg: u8) -> u8 {
    [(1, 8), (2, 16), (4, 32), (8, 64)]
        .into_iter()
        .find(|&(b, _)| bit(SIZE_MASK[b], arg))
        .map_or(0, |(_, s)| s)
}

/// One encoding and the name of its opcode.
struct Ent {
    name: Vec<u8>,
    ins: Inst,
}

impl Ent {
    fn opcode(&self, j: usize) -> i64 {
        i64::from(self.ins.opcode.get(j).copied().unwrap_or(0))
    }

    fn last(&self) -> i64 {
        self.opcode(self.ins.opcode.len().wrapping_sub(1))
    }

    fn sti(&self) -> i64 {
        i64::from(self.ins.flags & sym::IEF_STI_LIKE)
    }

    /// `opcode_cnt` less the register byte of an `IEF_STI_LIKE` entry.
    fn cnt(&self) -> usize {
        self.ins.opcode.len() - usize::from(self.sti() != 0)
    }

    fn x64(&self) -> bool {
        bit(INS64_MASK, self.ins.arg1)
            || bit(INS64_MASK, self.ins.arg2)
            || self.ins.flags & sym::IEF_48_REX != 0
    }

    fn uasm_slash(&self) -> u8 {
        if self.sti() != 0 && self.ins.slash != sym::SV_I_REG {
            SV_STI_LIKE
        } else {
            self.ins.slash
        }
    }
}

/// `InstEntriesCompare` (UAsm.HC:1).
fn compare(a: &Ent, b: &Ent) -> i64 {
    let (c1, c2) = (a.cnt(), b.cnt());
    let mut j = 0;
    while j < c1 && j < c2 {
        let r = a.opcode(j) - b.opcode(j);
        if r != 0 {
            return r;
        }
        j += 1;
    }
    let flag = |e: &Ent, f| i64::from(e.ins.flags & f);
    let imm64 = |e: &Ent| i64::from(e.ins.arg2 == IMM64 || e.ins.arg2 == UIMM64);
    let ins64 = |e: &Ent| i64::from(bit(INS64_MASK, e.ins.arg1) || bit(INS64_MASK, e.ins.arg2));
    if c1 != c2 {
        return c1 as i64 - c2 as i64;
    }
    if a.sti() != 0 && b.sti() != 0 {
        return a.opcode(j) - b.opcode(j);
    }
    [
        a.sti() - b.sti(),
        i64::from(a.ins.slash) - i64::from(b.ins.slash),
        flag(a, sym::IEF_OP_SIZE32) - flag(b, sym::IEF_OP_SIZE32),
        ins64(a) - ins64(b),
        flag(a, sym::IEF_48_REX) - flag(b, sym::IEF_48_REX),
    ]
    .into_iter()
    .find(|&r| r != 0)
    .unwrap_or_else(|| imm64(a) - imm64(b))
}

/// One decoded instruction.
pub struct Ins {
    /// The mnemonic and its operands, without the final new line.
    pub text: Vec<u8>,
    /// Its length in bytes.
    pub len: usize,
    /// The target of a branch (`_jmp_dst`).
    pub jmp_dst: Option<u64>,
}

/// The sorted tables of `UAsmHashLoad` (UAsm.HC:200).
pub struct Tables {
    ents: Vec<Ent>,
    t16_32: Vec<usize>,
    t64: Vec<usize>,
    int_names: Vec<u8>,
}

impl Tables {
    /// Builds both tables in the order the original's do: the opcodes as `cmp.asm_hash`
    /// holds them (by bucket, the newest first), sorted with the same quicksort, so that
    /// encodings which compare equal end up where they do there.
    pub fn new(syms: &Syms) -> Tables {
        let mut buckets = alloc::vec![Vec::new(); 1024];
        for (op, name) in syms.op_names.iter().enumerate() {
            buckets[(klib::hash::hash_str(name) & 1023) as usize].push(op);
        }
        let mut ents = Vec::new();
        for &op in buckets.iter().flat_map(|b| b.iter().rev()) {
            for ins in &syms.opcodes[op] {
                let name = syms.op_names[op].clone();
                ents.push(Ent {
                    name,
                    ins: ins.clone(),
                });
            }
        }
        let sort = |keep: &dyn Fn(&Ent) -> bool| {
            let mut t: Vec<i64> = (0..ents.len() as i64)
                .filter(|&i| keep(&ents[i as usize]))
                .collect();
            klib::qsort::qsort_i64(&mut t, &mut |a, b| {
                compare(&ents[a as usize], &ents[b as usize])
            });
            t.into_iter().map(|i| i as usize).collect()
        };
        let t16_32 = sort(&|_| true);
        let t64 = sort(&|e| e.ins.flags & sym::IEF_NOT_IN_64_BIT == 0);
        let mut int_names = klib::hash::SYS_DEFINES
            .iter()
            .find(|d| d.0 == b"ST_INT_NAMES")
            .map_or(Vec::new(), |d| d.1.to_vec());
        int_names.push(0);
        Tables {
            ents,
            t16_32,
            t64,
            int_names,
        }
    }

    /// `InstEntryFind` (UAsm.HC:66): a binary search on the bytes at `rip`.
    fn find(&self, rip: &dyn Fn(usize) -> i64, opsize: i64, seg_size: i64) -> &Ent {
        let table = if seg_size == 64 {
            &self.t64
        } else {
            &self.t16_32
        };
        let (mut i, mut j) = (0, table.len().saturating_sub(1));
        let k = loop {
            let k = (i + j) >> 1;
            let m = self.ent_cmp(&self.ents[table[k]], rip, opsize);
            if m > 0 {
                if k == i {
                    break j;
                }
                i = k;
            } else if m < 0 {
                if k - i <= 1 {
                    break i;
                }
                j = k;
            } else {
                break k;
            }
        };
        &self.ents[table[k]]
    }

    /// The comparison inside `InstEntryFind` (UAsm.HC:87-180).
    fn ent_cmp(&self, e: &Ent, rip: &dyn Fn(usize) -> i64, opsize: i64) -> i64 {
        let (arg1, arg2, flags) = (e.ins.arg1, e.ins.arg2, e.ins.flags);
        let mut n = 0;
        while n < e.cnt() {
            let mut o1 = rip(n);
            if n == e.ins.opcode.len() - 1 && flags & sym::IEF_PLUS_OPCODE != 0 {
                o1 &= -8;
            }
            let m = o1 - e.opcode(n);
            n += 1;
            if m != 0 {
                return m;
            }
        }
        let r = rip(n);
        let mem_reg = (bit(MEM_MASK, arg1) || bit(MEM_MASK, arg2)) && r & 0xC0 == 0xC0;
        let size_cmp = || {
            if opsize == 16 {
                (flags & sym::IEF_OP_SIZE32 != 0).then_some(-1)
            } else {
                (flags & sym::IEF_OP_SIZE16 != 0).then_some(1)
            }
        };
        let wide = opsize == 64 || arg1 == M64 || arg2 == M64;
        match e.uasm_slash() {
            s @ 0..=7 => {
                let m = (r >> 3 & 7) - i64::from(s);
                if m != 0 || mem_reg {
                    return if mem_reg { 1 } else { m };
                }
                if let Some(m) = size_cmp() {
                    m
                } else if wide {
                    i64::from(!e.x64())
                } else {
                    -i64::from(e.x64())
                }
            }
            sym::SV_I_REG => (r >> 3) - (e.last() >> 3),
            SV_STI_LIKE => match (r >> 3) - (e.last() >> 3) {
                0 => r - e.last(),
                m => m,
            },
            _ => {
                if let Some(m) = size_cmp() {
                    m
                } else if wide {
                    // The original goes on to compare `arg2` with the entry's own `arg2`,
                    // which always gives 0 (UAsm.HC:163-167).
                    let imm_only = arg2 == NONE && is_imm(arg1);
                    i64::from(!e.x64() && !imm_only)
                } else {
                    -i64::from(e.x64())
                }
            }
        }
    }

    /// `Ui` (UAsm.HC:240) with `just_ins` set: decodes the instruction at `code[0]`,
    /// which lies at address `rip`. Bytes past the end of `code` read as 0. `rel` gives
    /// the text of a branch target.
    pub fn ui(
        &self,
        code: &[u8],
        rip: u64,
        seg_size: i64,
        rel: &mut dyn FnMut(u64) -> Vec<u8>,
    ) -> Ins {
        let byte = |p: usize| i64::from(code.get(p).copied().unwrap_or(0));
        let le = |p: usize, n: usize| (0..n).rev().fold(0u64, |v, i| v << 8 | byte(p + i) as u64);
        let (mut opsize, mut opadd) = match seg_size {
            16 => (16, 16),
            32 => (32, 32),
            _ => (32, 64),
        };
        let mut segs = Vec::new();
        let (mut rex, mut rex_r, mut rex_x, mut rex_b) = (false, 0, 0, 0);
        let mut p = 0;
        loop {
            let seg: &[u8] = match byte(p) {
                0x2E => b"CS:",
                0x36 => b"SS:",
                0x3E => b"DS:",
                0x26 => b"ES:",
                0x64 => b"FS:",
                0x65 => b"GS:",
                0x66 => {
                    opsize = if opsize == 16 { 32 } else { 16 };
                    b""
                }
                0x67 => {
                    opadd = if opadd == 16 { 32 } else { 16 };
                    b""
                }
                b @ 0x40..=0x4F if seg_size == 64 => {
                    rex = true;
                    if b >= 0x48 {
                        opsize = 64;
                    }
                    rex_b = (b & 1) << 3;
                    rex_x = (b >> 1 & 1) << 3;
                    rex_r = (b >> 2 & 1) << 3;
                    b""
                }
                _ => break,
            };
            if segs.len() < 24 {
                segs.extend_from_slice(seg);
            }
            p += 1;
        }

        let at = |p: usize| move |n: usize| byte(p + n);
        let mut e = self.find(&at(p), opsize, seg_size);
        if opsize == 32 && seg_size == 64 {
            let e2 = self.find(&at(p), 64, seg_size);
            let modrm = byte(p + 1);
            if !core::ptr::eq(e, e2) && e2.ins.flags & sym::IEF_REX_ONLY_R8_R15 != 0
                || e2.ins.flags & sym::IEF_REX_XOR_LIKE != 0 && modrm >> 3 & 7 == modrm & 7
            {
                e = e2;
            }
        }
        p += e.ins.opcode.len();
        let ins = &e.ins;
        let (arg1, arg2) = (ins.arg1, ins.arg2);
        let (size1, size2) = (size(arg1), size(arg2));
        let mut st1 = Vec::new();
        let mut st2 = Vec::new();
        for (st, arg, size) in [(&mut st1, arg1, size1), (&mut st2, arg2, size2)] {
            if size != 0 {
                let sign = if bit(SIGNED_MASK, arg) { 'I' } else { 'U' };
                st.extend(format!("{sign}{size} ").bytes());
            }
        }

        if ins.flags & sym::IEF_PLUS_OPCODE != 0 {
            let rm = byte(p - 1) - e.last() + rex_b;
            let (st, size) = if (R8..=R64).contains(&arg1) {
                (&mut st1, size1)
            } else {
                (&mut st2, size2)
            };
            if let Some(l) = regs(size, rex) {
                st.extend_from_slice(sub(l, rm));
            }
        }

        let is_rm = |a: u8| (RM8..=RM64).contains(&a) || (M8..=M64).contains(&a);
        if is_rm(arg1) || is_rm(arg2) {
            let swap = is_rm(arg2);
            let (ra2, ra1_size, ra2_size, rst1, rst2) = if swap {
                (arg1, size2, size1, &mut st2, &mut st1)
            } else {
                (arg2, size1, size2, &mut st1, &mut st2)
            };
            rst1.extend_from_slice(&segs);
            let modrm = byte(p);
            p += 1;
            let md = modrm >> 6 & 3;
            let rm1 = (modrm & 7) + rex_b;
            let rm2 = (modrm >> 3 & 7) + rex_r;
            let mut sib = 0;
            if md < 3 && rm1 & 7 == 4 {
                sib = byte(p);
                p += 1;
            }
            if md == 1 {
                rst1.extend(format!("{:02X}", byte(p)).bytes());
                p += 1;
            } else if md == 2 {
                rst1.extend(format!("{:08X}", le(p, 4)).bytes());
                p += 4;
            }
            if ins.slash >= 8 {
                let l = if ra2 == SREG {
                    (rm2 <= 5).then_some(SEG_REGS)
                } else if !is_imm(ra2) {
                    regs(ra2_size, rex)
                } else {
                    None
                };
                if let Some(l) = l {
                    rst2.extend_from_slice(sub(l, rm2));
                }
            }
            if rm1 & 7 == 5 && md == 0 {
                let mut disp = le(p, 4) as i32 as u64;
                p += 4;
                if seg_size == 64 {
                    let imm = match ra2 {
                        IMM8 | UIMM8 => 1,
                        IMM16 | UIMM16 => 2,
                        IMM32 | UIMM32 => 4,
                        IMM64 | UIMM64 => 8,
                        _ => 0,
                    };
                    disp = disp.wrapping_add(rip.wrapping_add(p as u64 + imm));
                }
                rst1.extend(format!("[{disp:X}]").bytes());
            } else if md < 3 {
                if rm1 & 7 == 4 {
                    let r1 = (sib & 7) + rex_b;
                    let r2 = (sib >> 3 & 7) + rex_x;
                    let scale = 1 << (sib >> 6 & 3);
                    let l = if seg_size == 64 { U64_REGS } else { U32_REGS };
                    let (n1, n2) = (sub(l, r1), sub(l, r2));
                    let text = if r1 == 5 && md == 0 {
                        let disp = le(p, 4);
                        p += 4;
                        format!("{disp:08X}[{}*{scale}]", s(n2))
                    } else if r2 == 4 {
                        format!("[{}]", s(n1))
                    } else {
                        format!("[{}+{}*{scale}]", s(n1), s(n2))
                    };
                    rst1.extend(text.bytes());
                } else {
                    let l = match opadd {
                        16 => U16_REGS,
                        32 => U32_REGS,
                        _ => U64_REGS,
                    };
                    rst1.extend(format!("[{}]", s(sub(l, rm1))).bytes());
                }
            } else if let Some(l) = regs(ra1_size, rex) {
                rst1.extend_from_slice(sub(l, rm1));
            }
        }

        // The immediate and fixed operands; only the first can be a branch target.
        let mut jmp_dst = None;
        for (first, st, arg, size) in [
            (true, &mut st1, arg1, size1),
            (false, &mut st2, arg2, size2),
        ] {
            match arg {
                IMM8 | UIMM8 => {
                    let imm = byte(p);
                    p += 1;
                    st.extend(format!("{imm:02X}").bytes());
                    let name = sub(&self.int_names, imm);
                    if first && e.opcode(0) == 0xCD && !name.is_empty() {
                        // The source's format is a shifted space, then `%s` (UAsm.HC:534).
                        st.push(b' ');
                        st.extend_from_slice(name);
                    }
                }
                IMM16 | UIMM16 => {
                    st.extend(format!("{:04X}", le(p, 2)).bytes());
                    p += 2;
                }
                IMM32 | UIMM32 => {
                    st.extend(format!("{:08X}", le(p, 4)).bytes());
                    p += 4;
                }
                IMM64 | UIMM64 => {
                    st.extend(format!("{:016X}", le(p, 8)).bytes());
                    p += 8;
                }
                REL8..=REL32 if first => {
                    let n = 1 << (arg - REL8);
                    let disp = (le(p, n) << (64 - 8 * n)) as i64 >> (64 - 8 * n);
                    p += n;
                    let dst = rip.wrapping_add(p as u64).wrapping_add(disp as u64);
                    st.extend(rel(dst));
                    st.push(b' ');
                    jmp_dst = Some(dst);
                }
                MOFFS8..=MOFFS64 => {
                    st.extend_from_slice(&segs);
                    let n = if size == 8 {
                        1
                    } else if opadd == 16 {
                        2
                    } else {
                        4
                    };
                    let disp = le(p, n);
                    p += n;
                    st.extend(format!("[{disp:X}]").bytes());
                }
                AL..=DX | SS..=ST0 => {
                    st.extend_from_slice(sub(FIXED_REGS, i64::from(arg - AL)));
                }
                STI => st.extend_from_slice(sub(FSTK_REGS, byte(p - 1) - e.last())),
                _ => {}
            }
        }
        if ins.flags & sym::IEF_ENDING_ZERO != 0 {
            p += 1;
        }
        let mut text = e.name.clone();
        if !st1.is_empty() {
            text.push(b'\t');
            text.extend(st1);
        }
        if !st2.is_empty() {
            text.push(b',');
            text.extend(st2);
        }
        Ins {
            text,
            len: p,
            jmp_dst,
        }
    }

    /// `Un` (UAsm.HC:668-682) over `code`, which lies at `addr`, in the kernel's columns:
    /// the address, the first 6 bytes and the instruction, and a second line for bytes 7
    /// to 12. Addresses and branch targets print as plain hex, without symbols or links.
    pub fn listing(&self, code: &[u8], addr: u64) -> Vec<u8> {
        let mut out = Vec::new();
        let mut p = 0;
        while p < code.len() {
            let rip = addr.wrapping_add(p as u64);
            let ins = self.ui(&code[p..], rip, 64, &mut |d| format!("{d:X}").into_bytes());
            let n = ins.len.max(1);
            let bytes = &code[p..(p + n).min(code.len())];
            for (k, b) in bytes.chunks(6).take(2).enumerate() {
                let hex: alloc::string::String = b.iter().map(|b| format!("{b:02X}")).collect();
                let at = rip.wrapping_add(6 * k as u64);
                out.extend(format!("{at:24X} {hex:<12}").bytes());
                if k == 0 {
                    out.push(b' ');
                    out.extend(&ins.text);
                }
                out.push(b'\n');
            }
            p += n;
        }
        out
    }
}

fn s(b: &[u8]) -> &str {
    core::str::from_utf8(b).unwrap_or("")
}
