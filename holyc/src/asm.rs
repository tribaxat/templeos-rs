//! The assembler of `asm {}` blocks: Compiler/Asm.HC, AsmLib.HC and AsmResolve.HC.
//! A block is assembled at address 0 while it is parsed; fields that depend on where
//! it lands are listed and patched when the code is placed (`CmpFixUpJITAsm`,
//! Compiler/CMain.HC:174-300). The tables come from `Syms::load_opcodes`.
use crate::ast::Expr;
use crate::enc::{AsmFix, Enc, Reloc};
use crate::exp::Val;
use crate::lex::{self, Tok};
use crate::prs::{Prs, R};
use crate::sym::{self, AsmSym, Inst, Sym};
use alloc::collections::BTreeMap;
use alloc::format;
use alloc::vec::Vec;

const REG_NONE: u8 = 32;
const RBP: u8 = 5;
// `REGT_*`, Kernel/KernelA.HH:742-750.
const REGT_R16: u8 = 2;
const REGT_R64: u8 = 4;
const REGT_SEG: u8 = 5;
const REGT_FSTK: u8 = 6;
// `ARGT_*`, KernelA.HH:1889-1946.
const REL8: u8 = 1;
const REL32: u8 = 3;
const IMM8: u8 = 4;
const IMM64: u8 = 7;
const UIMM8: u8 = 8;
const UIMM32: u8 = 10;
const UIMM64: u8 = 11;
const R64: u8 = 15;
const RM8: u8 = 16;
const RM64: u8 = 19;
const M8: u8 = 20;
const M64: u8 = 23;
const MOFFS8: u8 = 28;
const MOFFS64: u8 = 31;
const AL: u8 = 32;
const RAX: u8 = 35;
// `AKW_*`, Compiler/OpCodes.DD:188-213.
const AKW_ALIGN: u8 = 64;
const AKW_ORG: u8 = 65;
const AKW_I8: u8 = 67;
const AKW_I64: u8 = 70;
const AKW_U8: u8 = 72;
const AKW_U64: u8 = 75;
const AKW_DU8: u8 = 77;
const AKW_DU64: u8 = 80;
const AKW_DUP: u8 = 81;
const AKW_USE16: u8 = 82;
const AKW_USE64: u8 = 84;
const AKW_IMPORT: u8 = 85;
const AKW_LIST: u8 = 86;
const AKW_NOLIST: u8 = 87;
const AKW_BINFILE: u8 = 88;

/// `cmp.size_arg_mask`, Compiler/AsmInit.HC:61-65: the argument types an operand of
/// each size in bytes can be; 0 is "no size given".
pub(crate) const SIZE_MASK: [u64; 9] = [
    0x3F_F0FF_FFFE,
    0x11_1011_1112,
    0x22_2022_2224,
    0,
    0x04_4044_4448,
    0,
    0,
    0,
    0x08_8088_8880,
];

/// An assembled block that is not placed yet (`CAOT`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Blk {
    pub code: Vec<u8>,
    /// Fields that move with the code (`CAOTAbsAddr`).
    pub abss: Vec<AsmFix>,
    /// Exported `name::` labels and their positions.
    pub exports: Vec<(Vec<u8>, usize)>,
    /// Labels of a block inside a function, which `goto` reaches too (`CMT_ASM_LABEL`).
    pub labels: Vec<(Vec<u8>, usize)>,
    /// References to labels of the function (`IEF_GOTO_LABEL`): position, size,
    /// relative or not, name.
    pub gotos: Vec<(usize, u8, bool, Vec<u8>)>,
    /// What `LIST` printed: bytes, then the position and text of their lines.
    pub lst: Vec<u8>,
}

/// The state of `LIST` (`CAOTCtrl.lst*`, Asm.HC:990, AsmLib.HC:1-175).
#[derive(Default)]
struct Lst {
    on: bool,
    col: usize,
    file: Option<alloc::string::String>,
    line: Option<usize>,
    /// Byte offset of `line` in the file, once a line was listed, so listing is linear.
    off: Option<usize>,
    rip: usize,
    /// Code bytes already listed or stored while the listing was off.
    done: usize,
    /// 4- and 8-byte fields stored since then, which print as one number.
    words: Vec<(usize, usize)>,
}

/// A label or an `IMPORT` of the block (`CHashExport`); `val` is `None` while undefined.
#[derive(Clone, Copy, Default)]
struct Label {
    val: Option<usize>,
    import: bool,
}

/// The value of an operand expression (`CAsmNum`).
#[derive(Clone, Default)]
struct Num {
    i: i64,
    /// The expression and the `$` it saw, kept while a label in it is undefined
    /// (`machine_code`).
    expr: Option<(Expr, usize)>,
    /// The undefined labels (`CAsmUndefHash`); `local`: one is a `@@` label (`CCF_LOCAL`).
    undef: Vec<Vec<u8>>,
    local: bool,
    /// `abs_cnts.abs_addres` and `c_addres`: only odd or even matters. Positions in the
    /// block, and addresses outside it.
    abs: bool,
    c: bool,
}

/// `CAsmNum2`: a displacement or immediate field of an instruction.
#[derive(Clone, Default)]
struct Num2 {
    num: Num,
    cnt: u8,
    rel: i64,
    imm_flag: bool,
}

/// `CAsmArg`
#[derive(Clone, Default)]
struct Arg {
    num: Num,
    seg: u8,
    size: u8,
    reg1: u8,
    reg2: u8,
    reg1_type: u8,
    reg2_type: u8,
    scale: i64,
    indirect: bool,
    imm: bool,
    just_seg: bool,
}

/// `CAsmIns`: one candidate encoding.
#[derive(Clone, Default)]
struct Ins {
    idx: usize,
    imm: Num2,
    disp: Num2,
    cnt: usize,
    last: u8,
    rex: u8,
    modrm: u8,
    sib: u8,
    has_rex: bool,
    has_modrm: bool,
    has_sib: bool,
    addr_prefix: bool,
    op_prefix: bool,
    is_dft: bool,
}

/// `CAsmUnresolvedRef`
struct Unres {
    expr: Expr,
    dollar: usize,
    size: u8,
    rel: bool,
    rip: usize,
    rel_rip: i64,
    line: usize,
    u8_avail: bool,
}

/// The state of the block being assembled (`CAOTCtrl`, and the hash tables `CmpJoin`
/// makes for it, CMain.HC:60-73).
#[derive(Default)]
pub struct Asm {
    blk: Blk,
    seg_size: u8,
    args: [Arg; 2],
    /// Labels and imports of the block (`htc.glbl_hash_table`).
    labels: BTreeMap<Vec<u8>, Label>,
    /// `@@` labels since the last exported label (`htc.local_hash_table`).
    locals: BTreeMap<Vec<u8>, Label>,
    /// `local_unresolved` and `glbl_unresolved`
    unres: [Vec<Unres>; 2],
    org: bool,
    warn: Vec<&'static str>,
    lst: Lst,
}

fn rex(cur: &mut Ins, reg: u8, bit: u8) {
    if reg & 15 > 7 {
        cur.rex |= bit;
    }
    // RSPu8, RBPu8, RSIu8, RDIu8
    if reg >= 20 {
        cur.has_rex = true;
    }
}

impl Asm {
    /// True if `name` is a label or import of the block, which hides other symbols.
    pub fn has(&self, name: &[u8]) -> bool {
        self.locals.contains_key(name) || self.labels.contains_key(name)
    }

    fn rip(&self) -> usize {
        self.blk.code.len()
    }

    /// The bytes stored since the last call, as `AOTStoreCodeU8`, `U32` and `U64` print
    /// them while the listing is on (AsmLib.HC:18-99).
    fn lst_bytes(&mut self) {
        let end = self.rip();
        let l = &mut self.lst;
        let mut i = l.done;
        while l.on && i < end {
            let w = l.words.iter().find(|w| w.0 == i).map_or(1, |w| w.1);
            let w = w.min(end - i);
            if l.col >= 24 {
                self.blk.lst.push(b'\n');
                l.col = 0;
            }
            let v = self.blk.code[i..i + w]
                .iter()
                .rev()
                .fold(0u64, |v, &b| v << 8 | u64::from(b));
            let s = format!("{v:0n$X} ", n = w * 2);
            self.blk.lst.extend_from_slice(s.as_bytes());
            l.col += s.len();
            i += w;
        }
        l.done = end;
        l.words.clear();
    }

    /// The offset in the block of a label defined so far, for `#assert` inside the block
    /// (Adam/Opt/Boot/BootDVD.HC:188).
    pub fn label_at(&self, name: &[u8]) -> Option<usize> {
        self.locals.get(name).or_else(|| self.labels.get(name))?.val
    }

    /// `AsmMakeArgMask`, Asm.HC:177-266: the argument types operand `k` can be.
    #[allow(clippy::match_overlapping_arm)] // the arms are tried in order, as the if-chain of the original
    fn arg_mask(&mut self, k: usize) -> u64 {
        let seg64 = self.seg_size == 64;
        let a = &mut self.args[k];
        if a.just_seg {
            // ES, CS, SS, DS, FS, GS as `ARGT_*`, each with `ARGT_SREG`.
            return 1 << 39 | 1u64 << [42, 45, 40, 41, 43, 44][usize::from(a.seg) % 6];
        }
        if a.reg1_type == REGT_FSTK {
            return if a.reg1 != 0 { 1 << 47 } else { 3 << 46 };
        }
        let mut res = SIZE_MASK[usize::from(a.size)];
        if seg64 {
            res &= 0xFF_0FFF_FFFF;
        }
        if a.reg1 != REG_NONE && a.imm && a.num.i == 0 && a.num.expr.is_none() {
            a.imm = false; // zero displacement
        }
        if a.reg2 != REG_NONE || a.scale != 1 {
            return res & 0x00_00FF_0000;
        }
        res &= match (a.indirect, a.imm) {
            (true, true) => 0x00_FFFF_0000,
            (true, false) => 0x00_0FFF_0000,
            (false, true) => 0x00_0F00_0FFE,
            (false, false) => 0x3F_0FFF_F000,
        };
        if a.seg != REG_NONE {
            res &= 0x00_FFFF_0000;
        }
        let i = a.num.i;
        if a.reg1 != REG_NONE {
            res &= 0x3F_00FF_F000;
            if !a.indirect {
                res &= 0xFF_FF0F_FFFF;
            }
        } else if a.indirect {
            res &= 0x00_FFFF_0000;
        } else if i < 0 {
            res &= match i {
                -0x80.. => 0x8FE,
                -0x8000.. => 0x8EE,
                -0x8000_0000.. => 0x8CE,
                _ => 0x88E,
            };
        } else {
            res &= match i {
                ..=0x7F => 0xFFE,
                ..=0xFF => 0xFEE,
                ..=0x7FFF => 0xEEE,
                ..=0xFFFF => 0xECE,
                ..=0x7FFF_FFFF => 0xCCE,
                ..=0xFFFF_FFFF => 0xC8E,
                _ => 0x88E,
            };
        }
        // AL to RAX, CL and DX stay only for the register they name.
        res & !match a.reg1 {
            0 => 0x30_0000_0000u64,
            1 => 0x2F_0000_0000,
            2 => 0x1F_0000_0000,
            _ => 0x3F_0000_0000,
        }
    }

    /// The ModR/M, SIB and displacement of memory or register operand `a`
    /// (Asm.HC:484-565 for one operand, 634-712 for two).
    fn mem(&self, cur: &mut Ins, a: &Arg, one: bool) {
        let rip = a.imm && a.indirect && a.reg1 == REG_NONE;
        let rip_rel = |cur: &mut Ins| {
            cur.modrm = (cur.modrm & 0xF8) + 5;
            cur.disp.num = a.num.clone();
            cur.disp.cnt = 4;
            if self.seg_size == 64 {
                cur.disp.imm_flag = false;
            }
        };
        if one && rip {
            return rip_rel(cur);
        }
        let mut complete = false;
        if a.reg2 == REG_NONE && a.scale == 1 {
            if one || a.reg1 != REG_NONE {
                cur.modrm |= a.reg1 & 7;
                rex(cur, a.reg1, 1);
            }
        } else {
            cur.modrm |= 4;
            cur.has_sib = true;
            cur.sib = match a.scale {
                2 => 0x40,
                4 => 0x80,
                8 => 0xC0,
                _ => 0,
            };
            rex(cur, a.reg1, 2);
            if a.reg2 == REG_NONE {
                complete = true;
                cur.sib |= ((a.reg1 & 7) << 3) + RBP;
                cur.disp.num = a.num.clone();
                cur.disp.cnt = 4;
            } else {
                cur.sib |= ((a.reg1 & 7) << 3) + (a.reg2 & 7);
                rex(cur, a.reg2, 1);
                if a.reg2 & 7 == RBP && !a.imm && a.indirect {
                    cur.modrm |= 0x40;
                    cur.disp.cnt = 1;
                    complete = true;
                }
            }
        }
        if complete {
        } else if rip {
            rip_rel(cur);
        } else if a.imm {
            cur.disp.num = a.num.clone();
            if a.num.expr.is_none() && i8::try_from(a.num.i).is_ok() {
                cur.modrm |= 0x40;
                cur.disp.cnt = 1;
            } else {
                cur.modrm |= 0x80;
                cur.disp.cnt = if self.seg_size == 16 { 2 } else { 4 };
            }
        } else if !a.indirect {
            cur.addr_prefix = false;
            cur.modrm |= 0xC0;
        } else if a.reg1 & 7 == RBP {
            cur.modrm |= 0x40;
            cur.disp.cnt = 1;
        }
    }

    /// Whether a REX prefix is stored (Asm.HC:756-760).
    fn has_rex(&self, cur: &Ins, flags: u16) -> bool {
        let same = self.args[0].reg1 == self.args[1].reg1;
        self.seg_size == 64
            && cur.rex & 0x40 == 0x40
            && (cur.rex != 0x40 || cur.has_rex)
            && (cur.rex & 7 != 0
                || !(flags & sym::IEF_REX_ONLY_R8_R15 != 0
                    || flags & sym::IEF_REX_XOR_LIKE != 0 && same && cur.modrm & 0xC0 == 0xC0))
    }

    /// `PrsAsmInst`, Asm.HC:395-812: picks the first shortest encoding the operands
    /// allow and stores it.
    fn inst(&mut self, ins: &[Inst], argcnt: usize, line: usize) -> Result<(), &'static str> {
        let within = |a: u8, lo: u8, hi: u8| (lo..=hi).contains(&a);
        let is_mem = |a: u8| within(a, RM8, RM64) || within(a, M8, M64);
        let is_imm = |a: u8| within(a, IMM8, IMM64) || within(a, UIMM8, UIMM64);
        let masks = [
            if argcnt > 0 { self.arg_mask(0) } else { 1 },
            if argcnt > 1 { self.arg_mask(1) } else { 1 },
        ];
        // Bit `t` of a mask; the original reads past the mask for the -1 of an
        // unknown type name, which no line of OpCodes.DD has.
        let bt = |m: u64, t: u8| t < 64 && m >> t & 1 != 0;
        let seg = self.seg_size;
        let (mut best, mut last_sib): (Option<Ins>, bool) = (None, false);
        let (mut u8_avail, mut second) = (false, false);
        for (idx, t) in ins.iter().enumerate() {
            let (arg1, arg2, f) = (t.arg1, t.arg2, t.flags);
            if arg1 == REL8 || arg2 == REL8 {
                u8_avail = true;
            }
            if !bt(masks[0], arg1)
                || !bt(masks[1], arg2)
                || (f & sym::IEF_NOT_IN_64_BIT != 0 && seg == 64)
            {
                continue;
            }
            let mut cur = Ins {
                idx,
                is_dft: f & sym::IEF_DFT != 0,
                last: t.opcode.last().copied().unwrap_or(0),
                ..Ins::default()
            };
            if seg == 64 {
                cur.rex = if f & sym::IEF_48_REX != 0 { 0x48 } else { 0x40 };
            }
            cur.disp.imm_flag = true;
            cur.imm.imm_flag = true;
            if t.slash < 8 {
                cur.modrm |= t.slash << 3;
                cur.has_modrm = true;
            }
            cur.op_prefix = seg == 16 && f & sym::IEF_OP_SIZE32 != 0
                || seg != 16 && f & sym::IEF_OP_SIZE16 != 0;
            // `OM_CB` to `OM_CD` are relative, `OM_IB` to `OM_ID` immediate.
            cur.imm.cnt = [0, 1, 2, 4, 0, 1, 2, 4][usize::from(t.om) % 8];
            if (1..=3).contains(&t.om) {
                cur.imm.imm_flag = false;
            }
            if let Some(b) = &best
                && !second
                && !b.is_dft
                && argcnt > 0
            {
                second = true;
                if self.args[..argcnt].iter().all(|a| a.size == 0) {
                    self.warn.push("no size specified at ");
                }
            }
            let (a1, a2) = (&self.args[0], &self.args[1]);
            if f & sym::IEF_PLUS_OPCODE != 0 && argcnt > 0 {
                if t.slash == sym::SV_R_REG {
                    let r = if argcnt == 2 && within(arg1, AL, RAX) {
                        a2.reg1
                    } else {
                        a1.reg1
                    };
                    cur.last |= r & 7;
                    rex(&mut cur, r, 1);
                } else if argcnt == 1 {
                    if a1.reg1_type == REGT_FSTK {
                        cur.last = cur.last.wrapping_add(a1.reg1);
                    }
                } else {
                    for a in [a1, a2] {
                        if a.reg1_type == REGT_FSTK {
                            cur.last |= a.reg1;
                        }
                    }
                }
            }
            let wide = |a: u8| a == R64 || a == RM64 || a == M64;
            if argcnt == 1 {
                if wide(arg1) {
                    cur.rex |= 8;
                }
                if is_mem(arg1) {
                    cur.addr_prefix = seg == 16;
                    cur.has_modrm = true;
                    self.mem(&mut cur, a1, true);
                } else if within(arg1, REL8, REL32) || is_imm(arg1) {
                    if arg1 == IMM64 || arg2 == UIMM64 {
                        cur.rex |= 8;
                    }
                    cur.imm.num = a1.num.clone();
                }
            } else if argcnt == 2 {
                if wide(arg1) || wide(arg2) {
                    cur.rex |= 8;
                }
                if is_mem(arg1) || is_mem(arg2) {
                    cur.addr_prefix = seg == 16;
                    cur.has_modrm = true;
                    // `m`: the memory operand, `r`: the other one.
                    let (m, r) = if is_mem(arg2) { (a2, a1) } else { (a1, a2) };
                    if t.slash == sym::SV_R_REG {
                        if r.just_seg {
                            cur.modrm |= r.seg << 3;
                        } else {
                            let reg = if r.reg1 == REG_NONE { m.reg1 } else { r.reg1 };
                            cur.modrm |= (reg & 7) << 3;
                            rex(&mut cur, reg, 4);
                        }
                    }
                    self.mem(&mut cur, m, false);
                } else if within(arg1, MOFFS8, MOFFS64) || within(arg2, MOFFS8, MOFFS64) {
                    let a = if within(arg1, MOFFS8, MOFFS64) {
                        a1
                    } else {
                        a2
                    };
                    cur.disp.num = a.num.clone();
                    cur.disp.cnt = if seg == 16 { 2 } else { 4 };
                    cur.addr_prefix = false;
                } else if is_imm(arg1) {
                    cur.imm.num = a1.num.clone();
                    cur.imm.cnt = 1 << ((arg1 - IMM8) & 3);
                    if cur.imm.cnt == 8 {
                        cur.rex |= 8;
                    }
                }
                if is_imm(arg2) {
                    cur.imm.num = a2.num.clone();
                    cur.imm.cnt = 1 << ((arg2 - IMM8) & 3);
                    if cur.imm.cnt == 8 {
                        cur.rex |= 8;
                    } else if arg2 == UIMM32 && f & sym::IEF_REX_ONLY_R8_R15 != 0 {
                        cur.rex &= !8;
                    }
                }
            }
            cur.cnt = t.opcode.len()
                + usize::from(cur.disp.cnt)
                + usize::from(cur.imm.cnt)
                + usize::from(cur.has_modrm)
                + usize::from(cur.has_sib)
                + usize::from(self.has_rex(&cur, f));
            last_sib = cur.has_sib;
            if best.as_ref().is_none_or(|b| cur.cnt < b.cnt)
                && !(f & sym::IEF_DONT_SWITCH_MODES != 0 && (cur.addr_prefix || cur.op_prefix))
            {
                best = Some(cur);
            }
        }
        let Some(mut best) = best else {
            return Err("Invalid inst at ");
        };
        let t = &ins[best.idx];
        let prefix = |a: &Arg| a.seg != REG_NONE && !a.just_seg;
        let seg_arg = if argcnt > 1 && prefix(&self.args[1]) {
            Some(1)
        } else if argcnt > 0 && prefix(&self.args[0]) {
            Some(0)
        } else {
            None
        };
        if let Some(k) = seg_arg {
            // `asm_seg_prefixes`, Asm.HC:393
            let p = [0x26, 0x2E, 0x36, 0x3E, 0x64, 0x65][usize::from(self.args[k].seg) % 6];
            self.blk.code.push(p);
        }
        if best.op_prefix {
            self.blk.code.push(0x66);
        }
        // The original tests the SIB of the last candidate, not of the chosen one.
        if best.addr_prefix || seg == 16 && last_sib {
            self.blk.code.push(0x67);
        }
        if self.has_rex(&best, t.flags) {
            self.blk.code.push(best.rex);
        }
        let n = t.opcode.len().saturating_sub(1);
        self.blk.code.extend_from_slice(&t.opcode[..n]);
        self.blk.code.push(best.last);
        if best.has_modrm {
            self.blk.code.push(best.modrm);
        }
        if best.has_sib {
            self.blk.code.push(best.sib);
        }
        let imm_cnt = best.imm.cnt;
        for (n, after) in [(&mut best.disp, imm_cnt), (&mut best.imm, 0)] {
            if n.cnt == 0 {
                continue;
            }
            // Both fields are relative to the end of the instruction.
            n.rel = (self.rip() + usize::from(n.cnt) + usize::from(after)) as i64;
            if !self.store(n, 1, u8_avail, line)? {
                return Ok(());
            }
        }
        if t.flags & sym::IEF_ENDING_ZERO != 0 {
            self.blk.code.push(0);
        }
        Ok(())
    }

    /// `AsmStoreNum`, Asm.HC:268-391: stores a field `cnt` times. False after the
    /// warning that a short branch would have reached.
    fn store(
        &mut self,
        n: &mut Num2,
        cnt: i64,
        u8_avail: bool,
        line: usize,
    ) -> Result<bool, &'static str> {
        if !n.imm_flag {
            n.num.i = n.num.i.wrapping_sub(n.rel);
        }
        let size = usize::from(n.cnt);
        for _ in 0..cnt {
            let rip = self.rip();
            let v = n.num.i;
            if let Some((expr, dollar)) = n.num.expr.clone() {
                self.unres[usize::from(!n.num.local)].push(Unres {
                    expr,
                    dollar,
                    size: n.cnt,
                    rel: !n.imm_flag,
                    rip,
                    rel_rip: n.rel,
                    line,
                    u8_avail,
                });
            } else if !n.imm_flag && !n.num.c {
                // With an address from outside the block the distance is known only
                // when the code is placed; `Enc::finish` checks it then.
                let fits = match size {
                    1 => i8::try_from(v).is_ok(),
                    2 => i16::try_from(v).is_ok(),
                    4 => i32::try_from(v).is_ok(),
                    _ => true,
                };
                if !fits {
                    return Err("Branch out of range at ");
                }
            }
            if if n.imm_flag { n.num.abs } else { n.num.c } {
                let reloc = if n.imm_flag { Reloc::Add } else { Reloc::Sub };
                self.blk.abss.push(AsmFix {
                    pos: rip,
                    size: n.cnt,
                    val: v,
                    reloc,
                });
            }
            // A field that reaches the next 64 KiB `CAOTBinBlk` prints byte by byte
            // (`AOTStoreCodeU32`, `U64`, AsmLib.HC:28-99).
            if size >= 4 && self.lst.on && rip >> 16 == (rip + size) >> 16 {
                self.lst.words.push((rip, size));
            }
            self.blk.code.extend_from_slice(&v.to_le_bytes()[..size]);
            if size > 1
                && u8_avail
                && n.num.expr.is_none()
                && !n.imm_flag
                && (-124..=123).contains(&v)
            {
                self.warn.push("could use I8 displacement at ");
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// Writes a resolved value over a field (`AOTStoreCodeU8At`), and into the entry
    /// that moves the field, if there is one.
    fn patch(&mut self, pos: usize, size: u8, v: i64, reloc: Option<Reloc>) {
        let n = usize::from(size);
        if let Some(b) = self.blk.code.get_mut(pos..pos + n) {
            b.copy_from_slice(&v.to_le_bytes()[..n]);
        }
        match self.blk.abss.iter_mut().find(|f| f.pos == pos) {
            Some(f) => f.val = v,
            None => {
                if let Some(reloc) = reloc {
                    self.blk.abss.push(AsmFix {
                        pos,
                        size,
                        val: v,
                        reloc,
                    });
                }
            }
        }
    }
}

impl Prs<'_> {
    /// `asm {}` or, with `one`, instructions that stand as statements in a function:
    /// `CmpJoin` around `PrsAsmBlk` (CMain.HC:35-155). At global scope the code is
    /// placed at once and its exported labels become symbols (`CmpFixUpJITAsm`).
    /// The current token is the `{` or the first opcode; a `}` is left current.
    pub(crate) fn asm_blk(&mut self, one: bool) -> R<Blk> {
        self.aotc = Asm {
            seg_size: 64,
            ..Asm::default()
        };
        let old = core::mem::replace(&mut self.asm, true);
        let r = self.asm_body(one).and_then(|_| self.asm_resolve(false));
        self.asm = old;
        // 5.03 prints the listing as it assembles, so it appears before an error too.
        self.aotc.lst_bytes();
        let a = core::mem::take(&mut self.aotc);
        if let Some(b) = &self.back
            && !a.blk.lst.is_empty()
            && let Some(ch) = b.put(&a.blk.lst)
        {
            let mut e = self.error(crate::run::ENDED.into());
            e.throw = Some(ch);
            return Err(e);
        }
        r?;
        let blk = a.blk;
        if self.fun.is_some() {
            // The original exports them when the function is compiled.
            if !blk.exports.is_empty() {
                return self.err("No exported labels in an asm blk of a fun at ");
            }
            return Ok(blk);
        }
        let mut addr = None;
        if let Some(b) = &mut self.back {
            if a.org {
                return self.err("ORG not supported ");
            }
            let mut e = Enc::new();
            e.buf = blk.code.clone();
            e.asm = blk.abss.clone();
            match b.place(&mut e) {
                Ok(at) => addr = Some(at),
                Err(m) => return self.err(m),
            }
        }
        for (name, pos) in &blk.exports {
            let at = addr.map_or(0, |a| a + *pos as u64);
            self.syms.add(name.clone(), Sym::Export(at));
        }
        Ok(blk)
    }

    /// The opcode or assembler keyword an identifier is, unless a label hides it.
    fn asm_sym(&self, n: &[u8]) -> Option<AsmSym> {
        match self.sym(n) {
            Some(Sym::Asm) if !self.aotc.has(n) => self.syms.asm.get(n).copied(),
            _ => None,
        }
    }

    /// `PrsAsmBlk`, Asm.HC:904-1114.
    fn asm_body(&mut self, one: bool) -> R<()> {
        if !one {
            self.expect(b'{', "Expecting '{' at ")?;
        }
        while self.tok != Tok::Eof && !self.is_op(b'}') {
            self.asm_line_lst();
            match self.tok.clone() {
                Tok::Ident(n) => match self.asm_sym(&n) {
                    Some(AsmSym::Kw(k)) => {
                        self.advance()?;
                        self.asm_directive(k)?;
                    }
                    Some(AsmSym::Op(op)) => {
                        self.advance()?;
                        self.asm_ins(op)?;
                    }
                    Some(_) => return self.err("Syntax error at "),
                    None => self.asm_label(n)?,
                },
                Tok::Op(c) if c == u16::from(b';') => self.advance()?,
                _ => return self.err("Syntax error at "),
            }
            let more = matches!(&self.tok, Tok::Ident(n)
                if matches!(self.asm_sym(n), Some(AsmSym::Kw(_) | AsmSym::Op(_))));
            if one && !more {
                break;
            }
        }
        self.aotc.lst_bytes();
        self.asm_resolve(true)
    }

    /// `AsmLineLst` (AsmLib.HC:147-175), before each statement of a block: lists the
    /// bytes of the last statement, then its lines, each behind the position it began at.
    fn asm_line_lst(&mut self) {
        self.aotc.lst_bytes();
        let (file, line) = (self.lex.pos().0, self.lex.line_start());
        let a = &mut self.aotc;
        if a.lst.on && a.lst.file.as_deref() == Some(file) {
            let from = a.lst.line.unwrap_or(line);
            let mut off = a.lst.off.filter(|_| a.lst.line.is_some());
            for n in from..line {
                let pad = 24usize.saturating_sub(a.lst.col);
                let s = format!("{:pad$}{:08X} ", "", a.lst.rip);
                a.blk.lst.extend_from_slice(s.as_bytes());
                let o = off.get_or_insert_with(|| self.lex.line_offset(n));
                a.blk.lst.extend_from_slice(&self.lex.line_text(o));
                a.blk.lst.push(b'\n');
                a.lst.col = 0;
            }
            a.lst.off = off.filter(|_| from <= line);
            a.lst.line = Some(line);
        } else {
            a.lst.line = None;
            a.lst.off = None;
            a.lst.file = Some(file.into());
        }
        a.lst.rip = a.rip();
    }

    /// A label definition, Asm.HC:1032-1101. The current token is its name.
    fn asm_label(&mut self, name: Vec<u8>) -> R<()> {
        let rip = self.aotc.rip();
        let a = &self.aotc;
        let known = match (a.locals.get(&name), a.labels.get(&name)) {
            (Some(l), _) => Some((*l, true)),
            (None, Some(l)) => Some((*l, false)),
            (None, None) => None,
        };
        match self.sym(&name) {
            _ if known.is_some() => {}
            // A symbol nothing was placed for has no address to compare with.
            None | Some(Sym::Export(0)) => {}
            // An exported label of an earlier block is elsewhere.
            Some(Sym::Export(_)) => return self.err("Redefinition at "),
            Some(_) => return self.err("Syntax error at "),
        }
        if matches!(known, Some((l, _)) if l.import && l.val.is_none()) {
            return self.err("attempt to define import at ");
        }
        self.advance()?;
        let dbl = self.tok == Tok::Op(lex::TK_DBL_COLON);
        let local = match known {
            Some((l, local)) if l.val.is_none() => local,
            Some((l, _)) if l.val == Some(rip) => {
                if !self.is_op(b':') && !dbl {
                    return self.err("Expecting ':' at ");
                }
                return self.advance();
            }
            Some(_) => return self.err("Redefinition at "),
            None => name.starts_with(b"@@"),
        };
        if !self.is_op(b':') && !(dbl && (!local || known.is_none())) {
            return self.err("Expecting ':' at ");
        }
        if local && dbl {
            return self.err("No local glbl exports at ");
        }
        let l = Label {
            val: Some(rip),
            import: false,
        };
        if local {
            self.aotc.locals.insert(name.clone(), l);
        } else {
            self.aotc.labels.insert(name.clone(), l);
        }
        if known.is_none() && self.fun.is_some() {
            self.aotc.blk.labels.push((name.clone(), rip));
        }
        if dbl {
            self.aotc.blk.exports.push((name, rip));
            self.asm_resolve(true)?;
        }
        self.advance()
    }

    /// An instruction after its opcode: operands as the first encoding of the opcode
    /// has them (Asm.HC:1008-1031).
    fn asm_ins(&mut self, op: usize) -> R<()> {
        let (arg1, arg2) = self.syms.opcodes[op]
            .first()
            .map_or((0, 0), |i| (i.arg1, i.arg2));
        let rel = |a: u8| (REL8..=REL32).contains(&a);
        let mut argcnt = 0;
        if arg1 != 0 {
            argcnt = 1;
            self.asm_arg(0, rel(arg1))?;
            if arg2 != 0 {
                argcnt = 2;
                self.expect(b',', "Expecting ',' at ")?;
                self.asm_arg(1, rel(arg2))?;
            }
        }
        let line = self.lex.pos().1;
        let r = self.aotc.inst(&self.syms.opcodes[op], argcnt, line);
        self.asm_warnings();
        r.or_else(|m| self.err(m))
    }

    fn asm_warnings(&mut self) {
        for w in core::mem::take(&mut self.aotc.warn) {
            self.warn(w);
        }
    }

    /// `PrsAsmArg`, Asm.HC:35-175.
    fn asm_arg(&mut self, k: usize, rel: bool) -> R<()> {
        self.aotc.args[k] = Arg {
            seg: REG_NONE,
            reg1: REG_NONE,
            reg2: REG_NONE,
            scale: 1,
            ..Arg::default()
        };
        loop {
            let entry = match &self.tok {
                Tok::Ident(n) if !self.aotc.has(n) => match self.sym(n) {
                    // A type name is also a size keyword.
                    Some(Sym::Asm | Sym::Class(_)) => self.syms.asm.get(n).copied(),
                    _ => None,
                },
                _ => None,
            };
            let a = &mut self.aotc.args[k];
            match entry {
                Some(AsmSym::Reg(ty, num)) => {
                    a.reg1_type = ty;
                    if ty == REGT_SEG {
                        a.seg = num;
                        self.advance()?;
                        if !self.is_op(b':') {
                            self.aotc.args[k].just_seg = true;
                            return Ok(());
                        }
                        self.advance()?;
                        continue;
                    }
                    a.size = if ty <= REGT_R64 { 1 << (ty - 1) } else { 8 };
                    a.reg1 = num;
                    return self.advance();
                }
                Some(AsmSym::Kw(kw)) => {
                    let size = match kw {
                        AKW_I8..=AKW_I64 => 1 << (kw - AKW_I8),
                        AKW_U8..=AKW_U64 => 1 << (kw - AKW_U8),
                        _ => return self.err("syntax error at "),
                    };
                    self.aotc.args[k].size = size;
                    self.advance()?;
                    continue;
                }
                _ => {}
            }
            if !self.is_op(b'[') {
                self.asm_imm(k)?;
                let wide = if self.aotc.seg_size == 16 { 2 } else { 4 };
                let a = &mut self.aotc.args[k];
                if a.size <= 1 && !rel && a.num.abs {
                    a.size = wide;
                }
                if !self.is_op(b'[') {
                    return Ok(());
                }
                continue;
            }
            self.aotc.args[k].indirect = true;
            self.advance()?;
            while self.tok != Tok::Eof && !self.is_op(b']') {
                let reg = match &self.tok {
                    Tok::Ident(n) => match self.asm_sym(n) {
                        Some(AsmSym::Reg(ty @ REGT_R16..=REGT_R64, num)) => Some((ty, num)),
                        _ => None,
                    },
                    _ => None,
                };
                let a = &mut self.aotc.args[k];
                if let Some((ty, num)) = reg {
                    a.reg2_type = ty;
                    if a.reg1 != REG_NONE {
                        a.reg2 = num;
                    } else if num & 7 == 4 {
                        // RSP and R12 as a base need a SIB with no index.
                        a.reg1 = 4;
                        a.reg2 = num;
                    } else {
                        a.reg1 = num;
                    }
                    self.advance()?;
                } else if self.is_op(b'*') {
                    self.advance()?;
                    let Tok::I64(scale) = self.tok else {
                        return self.err("Expecting scale factor at ");
                    };
                    let a = &mut self.aotc.args[k];
                    a.scale = scale;
                    if a.reg2 != REG_NONE {
                        core::mem::swap(&mut a.reg1, &mut a.reg2);
                        core::mem::swap(&mut a.reg1_type, &mut a.reg2_type);
                    }
                    self.advance()?;
                } else if self.is_op(b'+') {
                    self.advance()?;
                } else {
                    self.asm_imm(k)?;
                }
            }
            return self.expect(b']', "Missing ']' at ");
        }
    }

    /// `PrsAsmImm`, Asm.HC:1-33: the expression of operand `k`.
    fn asm_imm(&mut self, k: usize) -> R<()> {
        if self.aotc.args[k].imm {
            return self.err("Already one immediate at ");
        }
        let num = self.asm_num()?;
        let a = &mut self.aotc.args[k];
        a.imm = true;
        a.num = num;
        Ok(())
    }

    /// An expression as a `Num`: its value, or the expression itself if a label in it
    /// is not defined yet.
    fn asm_num(&mut self) -> R<Num> {
        let dollar = self.aotc.rip();
        let e = self.expr()?;
        let mut n = Num::default();
        let v = self.asm_val(&e, dollar, &mut n)?;
        if n.undef.is_empty() {
            n.i = v;
        } else {
            n.expr = Some((e, dollar));
        }
        Ok(n)
    }

    /// `AsmLexExpression`, AsmLib.HC:127-145: an expression that must have a value now.
    fn asm_expr(&mut self) -> R<i64> {
        let n = self.asm_num()?;
        if n.expr.is_some() {
            return self.err("Undefined sym at ");
        }
        Ok(n.i)
    }

    /// The value of an operand expression. The original compiles it and calls the
    /// code (`LexExpression2Bin`); here labels, `$` and frame offsets are computed,
    /// and what needs the running system is compiled and run by the back end.
    /// Counts in `n` what the result is relative to (PrsExp.HC:154, 620-720, 808-860).
    fn asm_val(&mut self, e: &Expr, dollar: usize, n: &mut Num) -> R<i64> {
        let amp = u16::from(b'&');
        let name = match e {
            Expr::Var(v) => Some(v),
            Expr::Unary(op, a) if *op == amp => match &**a {
                Expr::Var(v) => Some(v),
                _ => None,
            },
            _ => None,
        };
        if let Some(name) = name {
            let frame = (self.fun.zip(self.local(name)))
                .map(|(f, i)| &self.syms.funs[f].members[i])
                .filter(|_| !self.aotc.has(name));
            match frame {
                // `&var[RBP]`: the offset of a local variable in its frame.
                Some(m) if !m.is_static => {
                    if matches!(e, Expr::Var(_)) {
                        return self.err("Expecting '&' at ");
                    }
                    return Ok(m.offset);
                }
                Some(_) => {}
                None => {
                    if let Some(v) = self.asm_ref(name, n) {
                        return Ok(v);
                    }
                }
            }
        }
        match e {
            Expr::Int(i) => return Ok(*i),
            Expr::Dollar => {
                n.abs ^= true;
                return Ok(dollar as i64);
            }
            Expr::Unary(op, a) if b"-~!".contains(&(*op as u8)) && *op < 0x80 => {
                let v = self.asm_val(a, dollar, n)?;
                return Ok(match *op as u8 {
                    b'-' => v.wrapping_neg(),
                    b'~' => !v,
                    _ => (v == 0).into(),
                });
            }
            Expr::Bin(op, a, b) => {
                let (x, y) = (self.asm_val(a, dollar, n)?, self.asm_val(b, dollar, n)?);
                return match self.bin(*op, Val::I(x), Val::I(y)) {
                    Some(v) => Ok(v.i()),
                    None => self.err("Invalid expression at "),
                };
            }
            // The address of a HolyC function or variable.
            Expr::FunAddr(_) => n.c ^= true,
            Expr::Unary(op, _) if *op == amp => n.c ^= true,
            _ => {}
        }
        match self.eval(e).map(Ok).or_else(|| self.run_expr(e)) {
            Some(Ok(Val::I(i))) => Ok(i),
            Some(Ok(Val::F(f))) => Ok(f.to_bits() as i64),
            Some(Err(e)) => Err(e),
            // Without a back end nothing is placed and no address is known.
            None => Ok(0),
        }
    }

    /// The value of a label, an import or an exported symbol named `name`; `None` if
    /// the name is something else. An unknown name becomes an undefined label
    /// (`pu_new_sys_sym`, PrsExp.HC:812-828).
    fn asm_ref(&mut self, name: &[u8], n: &mut Num) -> Option<i64> {
        let a = &mut self.aotc;
        let (l, local) = match (a.locals.get(name), a.labels.get(name)) {
            (Some(l), _) => (*l, true),
            (None, Some(l)) => (*l, false),
            (None, None) => match self.syms.find(name) {
                Some(Sym::Export(0)) => {
                    n.undef.push(name.to_vec());
                    return Some(0);
                }
                Some(Sym::Export(at)) => {
                    n.c ^= true;
                    return Some(*at as i64);
                }
                Some(_) => return None,
                None => {
                    let local = self.fun.is_none() && name.starts_with(b"@@");
                    let table = if local { &mut a.locals } else { &mut a.labels };
                    table.insert(name.to_vec(), Label::default());
                    (Label::default(), local)
                }
            },
        };
        if !l.import {
            n.abs ^= true;
        }
        if l.val.is_none() {
            n.undef.push(name.to_vec());
            n.local |= local;
        }
        Some(l.val.unwrap_or(0) as i64)
    }

    /// `AOTLocalsResolve` and, at the end of the block, `AOTGlblsResolve` with the
    /// part of `CmpFixUpJITAsm` that binds imports (AsmResolve.HC, CMain.HC:226-282).
    fn asm_resolve(&mut self, local: bool) -> R<()> {
        for u in core::mem::take(&mut self.aotc.unres[usize::from(!local)]) {
            let mut n = Num::default();
            let mut v = self.asm_val(&u.expr, u.dollar, &mut n)?;
            // What an undefined name turned out to be: an import, or a label of the function.
            let (mut import, mut goto, mut skip) = (None, None, false);
            for name in n.undef {
                let l = self.aotc.labels.get(&name).copied();
                let text = alloc::string::String::from_utf8_lossy(&name).into_owned();
                match l {
                    // An exported symbol whose address is not known: nothing was placed.
                    None if !local && !self.aotc.locals.contains_key(&name) => skip = true,
                    Some(l) if !local && l.import => {
                        if import.is_some() {
                            let m = format!("Two imports in same expression not allowed {text} ");
                            return Err(self.error(m));
                        }
                        import = Some(name);
                    }
                    Some(_) if !local && self.fun.is_some() => goto = Some(name),
                    // Ahead of time the labels of all blocks of a module are one table.
                    Some(_) if !local && self.aot => skip = true,
                    _ => {
                        let m = format!("Undefined sym at line:{:04} {text} ", u.line);
                        return Err(self.error(m));
                    }
                }
            }
            let end = (u.rip + usize::from(u.size)) as i64;
            if let Some(name) = goto {
                self.aotc.blk.gotos.push((u.rip, u.size, u.rel, name));
            } else if let Some(name) = import {
                let at = self.asm_addr(&name)?;
                if u.rel {
                    self.aotc
                        .patch(u.rip, u.size, at.wrapping_sub(end), Some(Reloc::Sub));
                } else {
                    self.aotc.patch(u.rip, u.size, at, None);
                }
            } else if !skip {
                if u.rel {
                    v = v.wrapping_sub(u.rel_rip);
                    let fits = match u.size {
                        1 => i8::try_from(v).is_ok(),
                        2 => i16::try_from(v).is_ok(),
                        _ => true,
                    };
                    if !fits {
                        let m = format!("Branch out of range at line:{:04} ", u.line);
                        return Err(self.error(m));
                    }
                    if u.u8_avail && u.size > 1 && (-124..=123).contains(&v) {
                        self.warn("could use I8 displacement at ");
                    }
                }
                self.aotc.patch(u.rip, u.size, v, None);
            }
        }
        if local {
            self.aotc.locals.clear();
        }
        Ok(())
    }

    /// The address of the function, global variable or exported symbol an `IMPORT`
    /// names (CMain.HC:237-247).
    fn asm_addr(&mut self, name: &[u8]) -> R<i64> {
        let e = match self.syms.find(name) {
            Some(Sym::Export(at)) => return Ok(*at as i64),
            Some(Sym::Fun(_)) => Expr::FunAddr(name.to_vec()),
            Some(Sym::Glbl(_)) => Expr::Unary(
                u16::from(b'&'),
                alloc::boxed::Box::new(Expr::Var(name.to_vec())),
            ),
            _ => {
                let text = alloc::string::String::from_utf8_lossy(name).into_owned();
                return Err(self.error(format!("Unresolved Reference:{text} ")));
            }
        };
        match self.run_expr(&e) {
            Some(v) => Ok(v?.i()),
            None => Ok(0),
        }
    }

    /// A directive after its keyword, Asm.HC:925-1007.
    fn asm_directive(&mut self, k: u8) -> R<()> {
        match k {
            AKW_IMPORT => {
                while self.tok != Tok::Eof && !self.is_op(b';') {
                    let Tok::Ident(n) = self.tok.clone() else {
                        return self.err("Expecting identifier at ");
                    };
                    let l = Label {
                        val: None,
                        import: true,
                    };
                    self.aotc.labels.insert(n, l);
                    self.advance()?;
                    if self.is_op(b',') {
                        self.advance()?;
                    }
                }
                self.expect(b';', "Missing ';' at")
            }
            AKW_ORG => {
                if self.fun.is_some() {
                    return self.err("ORG not allowed in fun asm blk ");
                }
                if self.aotc.org {
                    return self.err("Just one org allowed ");
                }
                if self.aotc.rip() != 0 {
                    return self.err("ORG must be at beginning ");
                }
                self.aotc.org = true;
                self.asm_expr().map(|_| ())
            }
            AKW_ALIGN => {
                if self.fun.is_some() {
                    return self.err("ALIGN not allowed in fun asm blk ");
                }
                let i = self.asm_expr()?;
                if i <= 0 || i & (i - 1) != 0 {
                    return self.err("ALIGN must be power of two at ");
                }
                if !self.aot && i > 8 {
                    return self.err("In JIT mode, max ALIGN is 8 ");
                }
                self.expect(b',', "Expecting ',' at ")?;
                let fill = self.asm_expr()? as u8;
                let end = (self.aotc.rip() + i as usize - 1) & !(i as usize - 1);
                self.aotc.blk.code.resize(end, fill);
                Ok(())
            }
            AKW_DU8..=AKW_DU64 => self.asm_define(1 << (k - AKW_DU8)),
            AKW_BINFILE => {
                // shortcut: only the boot loaders of Adam/Opt/Boot use it, and they are
                // not compiled at boot; read the file here when something else does.
                if self.back.is_some() || !matches!(self.tok, Tok::Str(_)) {
                    return self.err("BINFILE not supported ");
                }
                self.advance()?;
                self.expect(b';', "Missing ';' at")
            }
            AKW_LIST | AKW_NOLIST => {
                self.aotc.lst_bytes();
                self.aotc.lst.on = k == AKW_LIST;
                Ok(())
            }
            AKW_USE16..=AKW_USE64 => {
                self.aotc.seg_size = 16 << (k - AKW_USE16);
                Ok(())
            }
            _ => self.err("Syntax error at "),
        }
    }

    /// `PrsAsmDefine`, Asm.HC:814-886: `DU8` to `DU64` with fields of `size` bytes.
    fn asm_define(&mut self, size: u8) -> R<()> {
        while self.tok != Tok::Eof && !self.is_op(b';') {
            if let Tok::Str(s) = &self.tok {
                self.aotc.blk.code.extend_from_slice(s);
                self.advance()?;
            } else {
                let mut n = Num2 {
                    num: self.asm_num()?,
                    cnt: size,
                    rel: 0,
                    imm_flag: true,
                };
                let mut cnt = 1;
                let dup = matches!(&self.tok, Tok::Ident(d)
                    if self.asm_sym(d) == Some(AsmSym::Kw(AKW_DUP)));
                if dup {
                    self.advance()?;
                    self.expect(b'(', "Expecting '(' at ")?;
                    let val = self.asm_num()?;
                    self.expect(b')', "Expecting ')' at ")?;
                    if val.expr.is_some() {
                        return self.err("Undefined sym at ");
                    }
                    if n.num.expr.is_some() {
                        return self.err("Undefined DUP cnt at ");
                    }
                    cnt = n.num.i;
                    n.num = val;
                }
                let line = self.lex.pos().1;
                if let Err(m) = self.aotc.store(&mut n, cnt, false, line) {
                    return self.err(m);
                }
            }
            if self.is_op(b',') {
                self.advance()?;
            }
        }
        self.expect(b';', "Missing ';' at")
    }
}
