//! x86-64 instruction encoder: one function per instruction form, writing into a byte
//! vector. Jumps, calls and RIP-relative operands are always 32-bit and are patched
//! by `finish` once the address of the code is known (Track-D-Back-End.md 4.1).
use alloc::vec::Vec;

pub const RAX: u8 = 0;
pub const RCX: u8 = 1;
pub const RDX: u8 = 2;
pub const RBX: u8 = 3;
pub const RSP: u8 = 4;
pub const RBP: u8 = 5;
pub const RSI: u8 = 6;
pub const RDI: u8 = 7;
pub const R8: u8 = 8;
pub const R9: u8 = 9;
pub const R10: u8 = 10;
pub const R11: u8 = 11;
pub const R12: u8 = 12;
pub const R13: u8 = 13;
pub const R14: u8 = 14;
pub const R15: u8 = 15;

/// Condition codes, the low nibble of `Jcc` and `SETcc`.
pub const CC_B: u8 = 0x2;
pub const CC_AE: u8 = 0x3;
pub const CC_E: u8 = 0x4;
pub const CC_NE: u8 = 0x5;
pub const CC_BE: u8 = 0x6;
pub const CC_A: u8 = 0x7;
pub const CC_L: u8 = 0xC;
pub const CC_GE: u8 = 0xD;
pub const CC_LE: u8 = 0xE;
pub const CC_G: u8 = 0xF;

/// Target of a 32-bit relative field.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum To {
    Abs(u64),
    Label(usize),
}

/// A register or memory operand.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Rm {
    R(u8),
    /// `[base+disp]`
    M(u8, i32),
    /// `[RIP+disp32]` reaching the target
    Rip(To),
}

struct Fix {
    /// Position of the 32-bit field, and the end of its instruction.
    pos: usize,
    end: usize,
    to: To,
}

/// What moves a field of an assembler block when its code is placed.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Reloc {
    /// The address of the code is added (`AAT_ADD_*`, Compiler/CMain.HC:183-196).
    Add,
    /// The address of the code is subtracted (`AAT_SUB_*`).
    Sub,
    /// The distance from the end of the field to a label (`IET_REL_*` with
    /// `IEF_GOTO_LABEL`, CMain.HC:226-282).
    Rel(usize),
    /// The address of a label (`IET_IMM_*`).
    Imm(usize),
}

/// A field of `size` bytes at `pos` whose value before the move is `val`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AsmFix {
    pub pos: usize,
    pub size: u8,
    pub val: i64,
    pub reloc: Reloc,
}

#[derive(Default)]
pub struct Enc {
    pub buf: Vec<u8>,
    labels: Vec<Option<usize>>,
    fixes: Vec<Fix>,
    /// Fields of assembler blocks.
    pub asm: Vec<AsmFix>,
}

impl Enc {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn label(&mut self) -> usize {
        self.labels.push(None);
        self.labels.len() - 1
    }

    pub fn place(&mut self, l: usize) {
        self.labels[l] = Some(self.buf.len());
    }

    /// Places a label at a position of code already written.
    pub fn place_at(&mut self, l: usize, pos: usize) {
        self.labels[l] = Some(pos);
    }

    pub fn is_placed(&self, l: usize) -> bool {
        self.labels[l].is_some()
    }

    pub fn pos(&self, l: usize) -> Option<usize> {
        self.labels[l]
    }

    fn rel32(&mut self, to: To, after: usize) {
        let pos = self.buf.len();
        self.buf.extend([0; 4]);
        self.fixes.push(Fix {
            pos,
            end: pos + 4 + after,
            to,
        });
    }

    /// A 32-bit field holding `to - (addr of the field's own table + base)`: switch tables.
    pub fn rel_entry(&mut self, to: usize, base: usize) {
        let pos = self.buf.len();
        self.buf.extend([0; 4]);
        self.fixes.push(Fix {
            pos,
            end: base,
            to: To::Label(to),
        });
    }

    /// Patches every relative field for code placed at `addr`. Fails if a label was
    /// never placed or a target is out of 32-bit reach.
    pub fn finish(&mut self, addr: u64) -> Option<&[u8]> {
        for f in &self.fixes {
            let target = match f.to {
                To::Abs(a) => a,
                To::Label(l) => addr.wrapping_add(self.labels[l]? as u64),
            };
            let d = target.wrapping_sub(addr.wrapping_add(f.end as u64)) as i64;
            let d = i32::try_from(d).ok()?;
            self.buf[f.pos..f.pos + 4].copy_from_slice(&d.to_le_bytes());
        }
        for f in &self.asm {
            let n = usize::from(f.size);
            let label = |l: usize| Some(self.labels.get(l).copied()?? as i64);
            let (v, signed) = match f.reloc {
                Reloc::Add => (f.val.wrapping_add(addr as i64), false),
                Reloc::Sub => (f.val.wrapping_sub(addr as i64), true),
                Reloc::Rel(l) => (label(l)? - (f.pos + n) as i64, true),
                Reloc::Imm(l) => (label(l)?.wrapping_add(addr as i64), false),
            };
            // The original stores without a check; its code heap is below 2 GB.
            let fits = match (n, signed) {
                (1, true) => i8::try_from(v).is_ok(),
                (2, true) => i16::try_from(v).is_ok(),
                (4, true) => i32::try_from(v).is_ok(),
                (4, false) => u32::try_from(v).is_ok(),
                _ => true,
            };
            if !fits {
                return None;
            }
            self.buf
                .get_mut(f.pos..f.pos + n)?
                .copy_from_slice(&v.to_le_bytes()[..n]);
        }
        Some(&self.buf)
    }

    /// Prefixes, REX, opcode, ModR/M with its SIB and displacement, then `imm`.
    /// `w` sets REX.W; `byte` forces a REX so that registers 4 to 7 are SPL to DIL.
    #[allow(clippy::too_many_arguments)] // one per field of the instruction
    pub fn op(&mut self, pre: &[u8], w: bool, byte: bool, opc: &[u8], reg: u8, rm: Rm, imm: &[u8]) {
        self.buf.extend_from_slice(pre);
        let b = match rm {
            Rm::R(r) | Rm::M(r, _) => r >> 3,
            Rm::Rip(_) => 0,
        };
        let rex = 0x40 | u8::from(w) << 3 | (reg >> 3 & 1) << 2 | b;
        let low_byte = |r: u8| (4..8).contains(&r);
        if rex != 0x40 || (byte && (low_byte(reg) || matches!(rm, Rm::R(r) if low_byte(r)))) {
            self.buf.push(rex);
        }
        self.buf.extend_from_slice(opc);
        let reg = (reg & 7) << 3;
        match rm {
            Rm::R(r) => self.buf.push(0xC0 | reg | r & 7),
            Rm::Rip(to) => {
                self.buf.push(reg | 5);
                self.rel32(to, imm.len());
            }
            Rm::M(base, disp) => {
                let md = if disp == 0 && base & 7 != RBP {
                    0
                } else if i8::try_from(disp).is_ok() {
                    0x40
                } else {
                    0x80
                };
                self.buf.push(md | reg | base & 7);
                if base & 7 == RSP {
                    self.buf.push(0x24);
                }
                match md {
                    0x40 => self.buf.push(disp as u8),
                    0x80 => self.buf.extend(disp.to_le_bytes()),
                    _ => {}
                }
            }
        }
        self.buf.extend_from_slice(imm);
    }

    pub fn byte(&mut self, b: &[u8]) {
        self.buf.extend_from_slice(b);
    }

    /// `MOV r,imm` in its shortest form.
    pub fn mov_ri(&mut self, r: u8, v: i64) {
        if v as u64 <= u32::MAX as u64 {
            if r >= 8 {
                self.buf.push(0x41);
            }
            self.buf.push(0xB8 + (r & 7));
            self.buf.extend((v as u32).to_le_bytes());
        } else if let Ok(v) = i32::try_from(v) {
            self.op(&[], true, false, &[0xC7], 0, Rm::R(r), &v.to_le_bytes());
        } else {
            self.buf.push(0x48 | r >> 3);
            self.buf.push(0xB8 + (r & 7));
            self.buf.extend(v.to_le_bytes());
        }
    }

    pub fn mov(&mut self, dst: u8, src: u8) {
        self.op(&[], true, false, &[0x89], src, Rm::R(dst), &[]);
    }

    /// `MOV r,[m]` with the width and extension of a `size`-byte value.
    pub fn load(&mut self, r: u8, m: Rm, size: i64, signed: bool) {
        match (size, signed) {
            (1, true) => self.op(&[], true, false, &[0x0F, 0xBE], r, m, &[]),
            (1, false) => self.op(&[], false, false, &[0x0F, 0xB6], r, m, &[]),
            (2, true) => self.op(&[], true, false, &[0x0F, 0xBF], r, m, &[]),
            (2, false) => self.op(&[], false, false, &[0x0F, 0xB7], r, m, &[]),
            (4, true) => self.op(&[], true, false, &[0x63], r, m, &[]),
            (4, false) => self.op(&[], false, false, &[0x8B], r, m, &[]),
            _ => self.op(&[], true, false, &[0x8B], r, m, &[]),
        }
    }

    /// `MOV [m],r` truncated to `size` bytes.
    pub fn store(&mut self, m: Rm, r: u8, size: i64) {
        match size {
            1 => self.op(&[], false, true, &[0x88], r, m, &[]),
            2 => self.op(&[0x66], false, false, &[0x89], r, m, &[]),
            4 => self.op(&[], false, false, &[0x89], r, m, &[]),
            _ => self.op(&[], true, false, &[0x89], r, m, &[]),
        }
    }

    pub fn lea(&mut self, r: u8, m: Rm) {
        self.op(&[], true, false, &[0x8D], r, m, &[]);
    }

    pub fn push(&mut self, r: u8) {
        if r >= 8 {
            self.buf.push(0x41);
        }
        self.buf.push(0x50 + (r & 7));
    }

    pub fn pop(&mut self, r: u8) {
        if r >= 8 {
            self.buf.push(0x41);
        }
        self.buf.push(0x58 + (r & 7));
    }

    pub fn push_m(&mut self, m: Rm) {
        self.op(&[], false, false, &[0xFF], 6, m, &[]);
    }

    pub fn call(&mut self, to: To) {
        self.buf.push(0xE8);
        self.rel32(to, 0);
    }

    pub fn call_rm(&mut self, m: Rm) {
        self.op(&[], false, false, &[0xFF], 2, m, &[]);
    }

    pub fn jmp(&mut self, to: To) {
        self.buf.push(0xE9);
        self.rel32(to, 0);
    }

    pub fn jmp_rm(&mut self, m: Rm) {
        self.op(&[], false, false, &[0xFF], 4, m, &[]);
    }

    pub fn jcc(&mut self, cc: u8, to: To) {
        self.buf.extend([0x0F, 0x80 | cc]);
        self.rel32(to, 0);
    }

    pub fn ret(&mut self, pop: u16) {
        if pop == 0 {
            self.buf.push(0xC3);
        } else {
            self.buf.push(0xC2);
            self.buf.extend(pop.to_le_bytes());
        }
    }

    /// `ADD`, `OR`, `ADC`, `SBB`, `AND`, `SUB`, `XOR`, `CMP` by their `/n` (0 to 7), `r/m,r`.
    pub fn alu(&mut self, n: u8, dst: Rm, src: u8) {
        self.op(&[], true, false, &[n << 3 | 1], src, dst, &[]);
    }

    pub fn alu_i(&mut self, n: u8, dst: Rm, v: i32) {
        if let Ok(b) = i8::try_from(v) {
            self.op(&[], true, false, &[0x83], n, dst, &[b as u8]);
        } else {
            self.op(&[], true, false, &[0x81], n, dst, &v.to_le_bytes());
        }
    }

    /// Group 3 on a 64-bit register: 2 NOT, 3 NEG, 4 MUL, 6 DIV, 7 IDIV.
    pub fn grp3(&mut self, n: u8, r: Rm) {
        self.op(&[], true, false, &[0xF7], n, r, &[]);
    }

    pub fn imul(&mut self, dst: u8, src: Rm) {
        self.op(&[], true, false, &[0x0F, 0xAF], dst, src, &[]);
    }

    /// Shifts by CL: 4 SHL, 5 SHR, 7 SAR.
    pub fn shift_cl(&mut self, n: u8, r: Rm) {
        self.op(&[], true, false, &[0xD3], n, r, &[]);
    }

    pub fn shift_i(&mut self, n: u8, r: Rm, by: u8) {
        self.op(&[], true, false, &[0xC1], n, r, &[by]);
    }

    pub fn cqo(&mut self) {
        self.buf.extend([0x48, 0x99]);
    }

    pub fn test(&mut self, a: u8, b: u8) {
        self.op(&[], true, false, &[0x85], b, Rm::R(a), &[]);
    }

    /// `SETcc AL` then `MOVZX EAX,AL`: a 0 or 1 in RAX.
    pub fn setcc(&mut self, cc: u8) {
        self.buf.extend([0x0F, 0x90 | cc, 0xC0, 0x0F, 0xB6, 0xC0]);
    }

    /// An SSE2 scalar double operation `F2 0F op xmm,xmm/m64`.
    pub fn sd(&mut self, opc: u8, x: u8, src: Rm) {
        self.op(&[0xF2], false, false, &[0x0F, opc], x, src, &[]);
    }

    /// `MOVQ xmm,r64`
    pub fn movq_xr(&mut self, x: u8, r: u8) {
        self.op(&[0x66], true, false, &[0x0F, 0x6E], x, Rm::R(r), &[]);
    }

    /// `MOVQ r64,xmm`
    pub fn movq_rx(&mut self, r: u8, x: u8) {
        self.op(&[0x66], true, false, &[0x0F, 0x7E], x, Rm::R(r), &[]);
    }

    /// `CVTSI2SD xmm,r64`
    pub fn cvtsi2sd(&mut self, x: u8, r: u8) {
        self.op(&[0xF2], true, false, &[0x0F, 0x2A], x, Rm::R(r), &[]);
    }

    /// `CVTTSD2SI r64,xmm`
    pub fn cvttsd2si(&mut self, r: u8, x: u8) {
        self.op(&[0xF2], true, false, &[0x0F, 0x2C], r, Rm::R(x), &[]);
    }

    /// `UCOMISD xmm,xmm`
    pub fn ucomisd(&mut self, a: u8, b: u8) {
        self.op(&[0x66], false, false, &[0x0F, 0x2E], a, Rm::R(b), &[]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn enc(f: impl FnOnce(&mut Enc)) -> Vec<u8> {
        let mut e = Enc::new();
        f(&mut e);
        e.finish(0x1000).unwrap().to_vec()
    }

    // Byte sequences from the Intel SDM volume 2 opcode tables.
    #[test]
    fn moves() {
        assert_eq!(enc(|e| e.mov_ri(RAX, 0x41)), [0xB8, 0x41, 0, 0, 0]);
        assert_eq!(
            enc(|e| e.mov_ri(R9, -1)),
            [0x49, 0xC7, 0xC1, 0xFF, 0xFF, 0xFF, 0xFF]
        );
        assert_eq!(
            enc(|e| e.mov_ri(RCX, 0x1_0000_0000)),
            [0x48, 0xB9, 0, 0, 0, 0, 1, 0, 0, 0]
        );
        assert_eq!(enc(|e| e.mov(RBP, RSP)), [0x48, 0x89, 0xE5]);
        assert_eq!(enc(|e| e.mov(R11, RAX)), [0x49, 0x89, 0xC3]);
        assert_eq!(
            enc(|e| e.load(RAX, Rm::M(RBP, 0x10), 8, true)),
            [0x48, 0x8B, 0x45, 0x10]
        );
        assert_eq!(
            enc(|e| e.load(RAX, Rm::M(RSP, 0), 1, true)),
            [0x48, 0x0F, 0xBE, 0x04, 0x24]
        );
        assert_eq!(
            enc(|e| e.load(RAX, Rm::M(RBP, 0), 2, false)),
            [0x0F, 0xB7, 0x45, 0]
        );
        assert_eq!(
            enc(|e| e.load(RAX, Rm::M(RCX, -0x100), 4, true)),
            [0x48, 0x63, 0x81, 0, 0xFF, 0xFF, 0xFF]
        );
        assert_eq!(
            enc(|e| e.load(RAX, Rm::M(R13, 0), 4, false)),
            [0x41, 0x8B, 0x45, 0]
        );
        assert_eq!(enc(|e| e.store(Rm::M(RCX, 0), RSI, 1)), [0x40, 0x88, 0x31]);
        assert_eq!(
            enc(|e| e.store(Rm::M(R12, 8), RAX, 2)),
            [0x66, 0x41, 0x89, 0x44, 0x24, 8]
        );
        assert_eq!(
            enc(|e| e.lea(RAX, Rm::M(RBP, -8))),
            [0x48, 0x8D, 0x45, 0xF8]
        );
    }

    #[test]
    fn stack_and_branches() {
        assert_eq!(enc(|e| e.push(RBP)), [0x55]);
        assert_eq!(enc(|e| e.pop(R10)), [0x41, 0x5A]);
        assert_eq!(enc(|e| e.ret(0)), [0xC3]);
        assert_eq!(enc(|e| e.ret(16)), [0xC2, 16, 0]);
        assert_eq!(enc(|e| e.call_rm(Rm::R(RAX))), [0xFF, 0xD0]);
        // A call to its own end, and a jump back to the start.
        assert_eq!(enc(|e| e.call(To::Abs(0x1005))), [0xE8, 0, 0, 0, 0]);
        let back = enc(|e| {
            let l = e.label();
            e.place(l);
            e.jcc(CC_NE, To::Label(l));
        });
        assert_eq!(back, [0x0F, 0x85, 0xFA, 0xFF, 0xFF, 0xFF]);
        // RIP-relative with an immediate after the displacement.
        let r = enc(|e| {
            e.op(
                &[],
                true,
                false,
                &[0xC7],
                0,
                Rm::Rip(To::Abs(0x100B)),
                &[1, 0, 0, 0],
            )
        });
        assert_eq!(r, [0x48, 0xC7, 0x05, 0, 0, 0, 0, 1, 0, 0, 0]);
        let mut e = Enc::new();
        e.call(To::Abs(0x1_0000_0000));
        assert!(e.finish(0).is_none());
    }

    #[test]
    fn arithmetic() {
        assert_eq!(enc(|e| e.alu(0, Rm::R(RAX), RCX)), [0x48, 0x01, 0xC8]);
        assert_eq!(enc(|e| e.alu(5, Rm::R(RSP), RAX)), [0x48, 0x29, 0xC4]);
        assert_eq!(
            enc(|e| e.alu_i(5, Rm::R(RSP), 0x20)),
            [0x48, 0x83, 0xEC, 0x20]
        );
        assert_eq!(
            enc(|e| e.alu_i(4, Rm::R(RSP), 0x100)),
            [0x48, 0x81, 0xE4, 0, 1, 0, 0]
        );
        assert_eq!(enc(|e| e.grp3(7, Rm::R(RCX))), [0x48, 0xF7, 0xF9]);
        assert_eq!(enc(|e| e.imul(RAX, Rm::R(RCX))), [0x48, 0x0F, 0xAF, 0xC1]);
        assert_eq!(enc(|e| e.shift_cl(7, Rm::R(RAX))), [0x48, 0xD3, 0xF8]);
        assert_eq!(enc(|e| e.setcc(CC_L)), [0x0F, 0x9C, 0xC0, 0x0F, 0xB6, 0xC0]);
        assert_eq!(enc(|e| e.sd(0x58, 0, Rm::R(1))), [0xF2, 0x0F, 0x58, 0xC1]);
        assert_eq!(enc(|e| e.movq_xr(1, RCX)), [0x66, 0x48, 0x0F, 0x6E, 0xC9]);
        assert_eq!(enc(|e| e.movq_rx(RAX, 0)), [0x66, 0x48, 0x0F, 0x7E, 0xC0]);
        assert_eq!(enc(|e| e.cvttsd2si(RAX, 0)), [0xF2, 0x48, 0x0F, 0x2C, 0xC0]);
    }
}
