//! The maths of `Kernel/KMathA.HC` and `Kernel/KMathB.HC` that `lib.rs` does not have.
//!
//! Arithmetic uses SSE2. Where SSE2 has no instruction (angle, power, exponential,
//! logarithms, truncation) the code runs the x87 instructions of the original.
//!
//! The `d3_*` functions take raw pointers, as HolyC callers pass them: the result may
//! be one of the operands, and it is written member by member in the original's order.

use crate::hc::{CD3, TASKf_NONTIMER_RAND};
use core::arch::asm;

/// The square root, by the x87 instruction as in the original (`FSQRT`, KMathA.HC).
pub fn sqrt(mut d: f64) -> f64 {
    // SAFETY: the x87 stack is left as it was found; `d` is a local.
    unsafe {
        asm!("fld qword ptr [{d}]", "fsqrt", "fstp qword ptr [{d}]", d = in(reg) &mut d,
            options(nostack));
    }
    d
}

/// `D3Norm` (Kernel/KMathA.HC:3).
///
/// # Safety
/// `d` points to a readable `CD3`.
pub unsafe fn d3_norm(d: *const CD3) -> f64 {
    // SAFETY: the caller's contract is that of `d3_norm_sqr`.
    sqrt(unsafe { d3_norm_sqr(d) })
}

/// `D3NormSqr` (Kernel/KMathA.HC:21).
///
/// # Safety
/// `d` points to a readable `CD3`.
pub unsafe fn d3_norm_sqr(d: *const CD3) -> f64 {
    // SAFETY: the caller guarantees `d` is readable.
    let d = unsafe { *d };
    d.x * d.x + d.y * d.y + d.z * d.z
}

/// `D3Dist` (Kernel/KMathA.HC:38).
///
/// # Safety
/// `d1` and `d2` point to readable `CD3`s.
pub unsafe fn d3_dist(d1: *const CD3, d2: *const CD3) -> f64 {
    // SAFETY: the caller's contract is that of `d3_dist_sqr`.
    sqrt(unsafe { d3_dist_sqr(d1, d2) })
}

/// `D3DistSqr` (Kernel/KMathA.HC:60).
///
/// # Safety
/// `d1` and `d2` point to readable `CD3`s.
pub unsafe fn d3_dist_sqr(d1: *const CD3, d2: *const CD3) -> f64 {
    // SAFETY: the caller guarantees both are readable.
    let (a, b) = unsafe { (*d1, *d2) };
    (a.x - b.x) * (a.x - b.x) + (a.y - b.y) * (a.y - b.y) + (a.z - b.z) * (a.z - b.z)
}

/// `D3Cross` (Kernel/KMathA.HC:81). Each member of the product is stored before the
/// next one is computed, so a product that is also a factor gets the original's result.
///
/// # Safety
/// `d1` and `d2` point to readable `CD3`s and `prod` to a writable one.
pub unsafe fn d3_cross(prod: *mut CD3, d1: *const CD3, d2: *const CD3) {
    // SAFETY: the caller guarantees the three pointers; members are read and written
    // by value, so the pointers may be equal.
    unsafe {
        (*prod).x = (*d1).y * (*d2).z - (*d1).z * (*d2).y;
        (*prod).y = (*d1).z * (*d2).x - (*d1).x * (*d2).z;
        (*prod).z = (*d1).x * (*d2).y - (*d1).y * (*d2).x;
    }
}

/// `D3Dot` (Kernel/KMathA.HC:112).
///
/// # Safety
/// `d1` and `d2` point to readable `CD3`s.
pub unsafe fn d3_dot(d1: *const CD3, d2: *const CD3) -> f64 {
    // SAFETY: the caller guarantees both are readable.
    let (a, b) = unsafe { (*d1, *d2) };
    a.x * b.x + a.y * b.y + a.z * b.z
}

/// `D3Add` (Kernel/KMathA.HC:130).
///
/// # Safety
/// `d1` and `d2` point to readable `CD3`s and `sum` to a writable one.
pub unsafe fn d3_add(sum: *mut CD3, d1: *const CD3, d2: *const CD3) {
    // SAFETY: the caller guarantees the three pointers.
    unsafe {
        (*sum).x = (*d1).x + (*d2).x;
        (*sum).y = (*d1).y + (*d2).y;
        (*sum).z = (*d1).z + (*d2).z;
    }
}

/// `D3Sub` (Kernel/KMathA.HC:148).
///
/// # Safety
/// `d1` and `d2` point to readable `CD3`s and `diff` to a writable one.
pub unsafe fn d3_sub(diff: *mut CD3, d1: *const CD3, d2: *const CD3) {
    // SAFETY: the caller guarantees the three pointers.
    unsafe {
        (*diff).x = (*d1).x - (*d2).x;
        (*diff).y = (*d1).y - (*d2).y;
        (*diff).z = (*d1).z - (*d2).z;
    }
}

/// `D3Mul` (Kernel/KMathA.HC:166).
///
/// # Safety
/// `d` points to a readable `CD3` and `prod` to a writable one.
pub unsafe fn d3_mul(prod: *mut CD3, s: f64, d: *const CD3) {
    // SAFETY: the caller guarantees both pointers.
    unsafe {
        (*prod).x = s * (*d).x;
        (*prod).y = s * (*d).y;
        (*prod).z = s * (*d).z;
    }
}

/// `D3Div` (Kernel/KMathA.HC:183).
///
/// # Safety
/// `d` points to a readable `CD3` and `quot` to a writable one.
pub unsafe fn d3_div(quot: *mut CD3, d: *const CD3, s: f64) {
    // SAFETY: the caller guarantees both pointers.
    unsafe {
        (*quot).x = (*d).x / s;
        (*quot).y = (*d).y / s;
        (*quot).z = (*d).z / s;
    }
}

/// `D3Zero` (Kernel/KMathA.HC:200).
///
/// # Safety
/// `dst` points to a writable `CD3`.
pub unsafe fn d3_zero(dst: *mut CD3) {
    // SAFETY: the caller's contract is that of `d3_equ`.
    unsafe { d3_equ(dst, 0.0, 0.0, 0.0) }
}

/// `D3Copy` (Kernel/KMathA.HC:211).
///
/// # Safety
/// `src` points to a readable `CD3` and `dst` to a writable one.
pub unsafe fn d3_copy(dst: *mut CD3, src: *const CD3) {
    // SAFETY: the caller guarantees both pointers.
    unsafe { *dst = *src }
}

/// `D3Equ` (Kernel/KMathA.HC:225).
///
/// # Safety
/// `dst` points to a writable `CD3`.
pub unsafe fn d3_equ(dst: *mut CD3, x: f64, y: f64, z: f64) {
    // SAFETY: the caller guarantees `dst` is writable.
    unsafe { *dst = CD3 { x, y, z } }
}

/// `D3AddEqu` (Kernel/KMathA.HC:238).
///
/// # Safety
/// `d` points to a readable `CD3` and `sum` to a readable and writable one.
pub unsafe fn d3_add_equ(sum: *mut CD3, d: *const CD3) {
    // SAFETY: the caller's contract is that of `d3_add`.
    unsafe { d3_add(sum, sum, d) }
}

/// `D3SubEqu` (Kernel/KMathA.HC:255).
///
/// # Safety
/// `d` points to a readable `CD3` and `diff` to a readable and writable one.
pub unsafe fn d3_sub_equ(diff: *mut CD3, d: *const CD3) {
    // SAFETY: the caller's contract is that of `d3_sub`.
    unsafe { d3_sub(diff, diff, d) }
}

/// `D3MulEqu` (Kernel/KMathA.HC:272).
///
/// # Safety
/// `prod` points to a readable and writable `CD3`.
pub unsafe fn d3_mul_equ(prod: *mut CD3, s: f64) {
    // SAFETY: the caller's contract is that of `d3_mul`.
    unsafe { d3_mul(prod, s, prod) }
}

/// `D3DivEqu` (Kernel/KMathA.HC:288).
///
/// # Safety
/// `quot` points to a readable and writable `CD3`.
pub unsafe fn d3_div_equ(quot: *mut CD3, s: f64) {
    // SAFETY: the caller's contract is that of `d3_div`.
    unsafe { d3_div(quot, quot, s) }
}

/// `D3Unit` (Kernel/KMathA.HC:304): a vector whose norm is zero stays as it is.
///
/// # Safety
/// `d` points to a readable and writable `CD3`.
pub unsafe fn d3_unit(d: *mut CD3) {
    // SAFETY: the caller's contract is that of `d3_norm` and `d3_div_equ`.
    unsafe {
        let norm = d3_norm(d);
        if norm.to_bits() != 0 {
            d3_div_equ(d, norm);
        }
    }
}

/// `_SQR` (Kernel/KMathA.HC:336). `Sqr` itself is a compiler intrinsic
/// (Kernel/KernelB.HH:106), so nothing calls the kernel's routine.
pub fn sqr(d: f64) -> f64 {
    d * d
}

/// `Sign` (Kernel/KMathA.HC:346): -1, 0 or 1. `FTST` reports a NaN as zero.
pub fn sign(d: f64) -> f64 {
    if d < 0.0 {
        -1.0
    } else if d > 0.0 {
        1.0
    } else {
        0.0
    }
}

/// `Arg` (Kernel/KMathA.HC:365): the angle of the point (`x`,`y`), x87 `FPATAN`.
/// The original repeats `FPATAN` while status flag C2 is set, which `FPATAN` does not
/// set; that loop is left out.
pub fn arg(x: f64, y: f64) -> f64 {
    let mut v = [x, y];
    // SAFETY: x87 instructions on an array owned by this function; the x87 stack is
    // left as it was found.
    unsafe {
        asm!(
            "fld qword ptr [{p} + 8]",
            "fld qword ptr [{p}]",
            "fpatan",
            "fstp qword ptr [{p}]",
            p = in(reg) v.as_mut_ptr(),
            options(nostack),
        );
    }
    v[0]
}

/// `Trunc` (Kernel/KMathA.HC:399).
pub fn trunc(d: f64) -> f64 {
    super::frndint(d, 3)
}

/// Two to the power of the value that the instructions `$head` leave on the x87 stack,
/// as `SYS_POW` and `_EXP` compute it: the control word truncates, and the exponent
/// and the power of its fraction pass through 64-bit stores. `$a` and `$b` are `f64`
/// variables the head may load; the result is left in `$b`.
macro_rules! pow2 {
    ($a:ident, $b:ident, $($head:literal),+) => {{
        let mut cw = [0u16; 2];
        // SAFETY: x87 control word and stack use on variables owned by the calling
        // function; the stack is left as it was found and the control word is restored.
        unsafe {
            asm!(
                "fnstcw word ptr [{cw}]",
                "movzx {t:e}, word ptr [{cw}]",
                "or {t:e}, 0x0F00", // truncate, 64-bit precision as on TempleOS
                "mov word ptr [{cw} + 2], {t:x}",
                "fldcw word ptr [{cw} + 2]",
                $($head,)+
                "fst qword ptr [{a}]",
                "frndint",
                "fld qword ptr [{a}]",
                "fsubrp st(1), st",
                "f2xm1",
                "fld1",
                "faddp st(1), st",
                "fstp qword ptr [{b}]",
                "fld qword ptr [{a}]",
                "fld qword ptr [{b}]",
                "fscale",
                "fstp qword ptr [{b}]",
                "fstp st(0)",
                "fldcw word ptr [{cw}]",
                cw = in(reg) cw.as_mut_ptr(),
                t = out(reg) _,
                a = in(reg) &mut $a,
                b = in(reg) &mut $b,
                options(nostack),
            );
        }
    }};
}

/// `Pow` (Kernel/KMathA.HC:461-521): `base` to the power `power`. Anything to the
/// power +0.0 is 1 and +0.0 to any other power is 0. A negative base gives the power
/// of its absolute value, negated when the truncated `power` is odd.
pub fn pow(base: f64, power: f64) -> f64 {
    if power.to_bits() == 0 {
        return 1.0;
    }
    if base.to_bits() == 0 {
        return 0.0;
    }
    let (mut a, mut b) = (base, power);
    pow2!(
        a,
        b,
        "fld qword ptr [{b}]",
        "fld qword ptr [{a}]",
        "fabs",
        "fyl2x"
    );
    if base.is_sign_negative() && super::to_i64(power) & 1 != 0 {
        -b
    } else {
        b
    }
}

/// `Exp` (Kernel/KMathA.HC:557).
pub fn exp(d: f64) -> f64 {
    let (mut a, mut b) = (d, 0f64);
    pow2!(a, b, "fldl2e", "fld qword ptr [{a}]", "fmulp st(1), st");
    b
}

/// `Log2` (Kernel/KMathA.HC:602): x87 `FLD1; FYL2X`.
pub fn log2(d: f64) -> f64 {
    let mut v = d;
    // SAFETY: x87 instructions on a stack slot owned by this function; the x87 stack
    // is left as it was found.
    unsafe {
        asm!(
            "fld1",
            "fld qword ptr [{p}]",
            "fyl2x",
            "fstp qword ptr [{p}]",
            p = in(reg) &mut v,
            options(nostack),
        );
    }
    v
}

/// `Ln` (Kernel/KMathA.HC:613): x87 `FLDLN2; FYL2X`.
pub fn ln(d: f64) -> f64 {
    let mut v = d;
    // SAFETY: x87 instructions on a stack slot owned by this function; the x87 stack
    // is left as it was found.
    unsafe {
        asm!(
            "fldln2",
            "fld qword ptr [{p}]",
            "fyl2x",
            "fstp qword ptr [{p}]",
            p = in(reg) &mut v,
            options(nostack),
        );
    }
    v
}

/// `Fldcw` (Kernel/KMathA.HC:624): sets the x87 control word. Only the x87 functions
/// of this crate see it; compiled Rust code computes with SSE2.
pub fn fldcw(w: u16) {
    // SAFETY: FLDCW reads the two bytes of `w`.
    unsafe { asm!("fldcw word ptr [{}]", in(reg) &w, options(readonly, nostack)) }
}

/// `Fstcw` (Kernel/KMathA.HC:631): the x87 control word.
pub fn fstcw() -> u16 {
    let mut w = 0u16;
    // SAFETY: FNSTCW writes the two bytes of `w`.
    unsafe { asm!("fnstcw word ptr [{}]", in(reg) &mut w, options(nostack)) }
    w
}

/// `Fstsw` (Kernel/KMathA.HC:640): the x87 status word.
pub fn fstsw() -> u16 {
    let w: u16;
    // SAFETY: FNSTSW writes AX only.
    unsafe { asm!("fnstsw ax", out("ax") w, options(nomem, nostack)) }
    w
}

/// `Fclex` (Kernel/KMathA.HC:645): clears the x87 exception flags.
pub fn fclex() {
    // SAFETY: FNCLEX changes the x87 status word only.
    unsafe { asm!("fnclex", options(nomem, nostack)) }
}

// The original compiler's `>` and `>=` are true when an operand is a NaN, and its `<`
// and `<=` are false; `clamp`, `min` and `max` keep that.

/// `Clamp` (Kernel/KMathB.HC:1).
pub fn clamp(d: f64, lo: f64, hi: f64) -> f64 {
    if d < lo {
        lo
    } else if d > hi || d.is_nan() || hi.is_nan() {
        hi
    } else {
        d
    }
}

/// `Min` (Kernel/KMathB.HC:10).
pub fn min(n1: f64, n2: f64) -> f64 {
    if n1 <= n2 { n1 } else { n2 }
}

/// `Max` (Kernel/KMathB.HC:18).
pub fn max(n1: f64, n2: f64) -> f64 {
    if n1 >= n2 || n1.is_nan() || n2.is_nan() {
        n1
    } else {
        n2
    }
}

// The integer functions divide by `to` as the original does: `to == 0` panics here
// where the original raises a divide error.

/// `FloorU64` (Kernel/KMathB.HC:36).
pub fn floor_u64(num: u64, to: u64) -> u64 {
    num - num % to
}

/// `CeilU64` (Kernel/KMathB.HC:41).
pub fn ceil_u64(num: u64, to: u64) -> u64 {
    let num = num.wrapping_add(to).wrapping_sub(1);
    num - num % to
}

/// `RoundI64` (Kernel/KMathB.HC:47): despite its name it truncates towards zero.
pub fn round_i64(num: i64, to: i64) -> i64 {
    num - num % to
}

/// `CeilI64` (Kernel/KMathB.HC:62). For a negative `num` it gives the multiple below
/// the one the name promises, as the original does.
pub fn ceil_i64(num: i64, to: i64) -> i64 {
    let n = num.wrapping_add(to).wrapping_sub(1);
    let n = n - n % to;
    if num >= 0 { n } else { n.wrapping_sub(to) }
}

const LIN_CONGRUE_A: i64 = 6364136223846793005;
const LIN_CONGRUE_C: i64 = 1442695040888963407;

/// The step all `Rand` functions share (Kernel/KMathB.HC:79-83), in HolyC precedence:
/// `>>` binds above `*`, and `^` above `+`. `tsc` is the time stamp counter, or `None`
/// when the task has `TASKf_NONTIMER_RAND` set.
fn rand_step(seed: &mut i64, tsc: Option<i64>) -> i64 {
    let res = *seed;
    *seed = (LIN_CONGRUE_A.wrapping_mul(res) ^ ((res & 0xFFFF_FFFF_0000) >> 16))
        .wrapping_add(LIN_CONGRUE_C)
        ^ tsc.unwrap_or(0);
    *seed
}

/// `RandI16` (Kernel/KMathB.HC:77).
pub fn rand_i16(seed: &mut i64, tsc: Option<i64>) -> i16 {
    rand_step(seed, tsc) as i16
}

/// `RandU16` (Kernel/KMathB.HC:87).
pub fn rand_u16(seed: &mut i64, tsc: Option<i64>) -> u16 {
    rand_step(seed, tsc) as u16
}

/// `RandI32` (Kernel/KMathB.HC:97).
pub fn rand_i32(seed: &mut i64, tsc: Option<i64>) -> i32 {
    rand_step(seed, tsc) as i32
}

/// `RandU32` (Kernel/KMathB.HC:107).
pub fn rand_u32(seed: &mut i64, tsc: Option<i64>) -> u32 {
    rand_step(seed, tsc) as u32
}

/// `RandI64` (Kernel/KMathB.HC:117).
pub fn rand_i64(seed: &mut i64, tsc: Option<i64>) -> i64 {
    rand_step(seed, tsc)
}

/// `RandU64` (Kernel/KMathB.HC:127).
pub fn rand_u64(seed: &mut i64, tsc: Option<i64>) -> u64 {
    rand_step(seed, tsc) as u64
}

/// `Rand` (Kernel/KMathB.HC:137): a number in [0,1).
pub fn rand(seed: &mut i64, tsc: Option<i64>) -> f64 {
    (rand_step(seed, tsc) & 0x3FFF_FFFF_FFFF_FFFF) as f64 / 0x4000_0000_0000_0000u64 as f64
}

/// `Seed` (Kernel/KMathB.HC:147) on a task's `rand_seed` and `task_flags`: a non-zero
/// `seed` makes the sequence repeatable, zero mixes `tsc` in. The original sets the
/// flag with a locked instruction; the caller owns both words here.
pub fn seed(rand_seed: &mut i64, task_flags: &mut u32, seed: i64, tsc: i64) -> i64 {
    if seed != 0 {
        *task_flags |= 1 << TASKf_NONTIMER_RAND;
        *rand_seed = seed;
    } else {
        *task_flags &= !(1 << TASKf_NONTIMER_RAND);
        *rand_seed ^= tsc;
    }
    *rand_seed
}

/// Not in the original: `n * mul / div` in 128 bits, so a counter of a fast clock converts
/// without overflowing (the HPET's at 100 MHz times 1,000,000 overflowed after 25 hours).
pub fn mul_div(n: i64, mul: i64, div: i64) -> i64 {
    (i128::from(n) * i128::from(mul) / i128::from(div)) as i64
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;
    use alloc::vec::Vec;

    #[test]
    fn mul_div_past_25_hours() {
        let hz = 100_000_000;
        assert_eq!(mul_div(hz, 1_000_000, hz), 1_000_000);
        let hours30 = 30 * 3600 * hz; // 30 hours of a 100 MHz counter
        assert_eq!(mul_div(hours30, 1_000_000, hz), 30 * 3600 * 1_000_000);
        assert_eq!(
            mul_div(i64::MAX, 1_000_000, hz),
            i64::MAX / hz * 1_000_000 + 547_758
        );
        // The edge where `n * 1_000_000` leaves 64 bits: one past it, i64 math would wrap.
        let edge = i64::MAX / 1_000_000;
        assert!(edge.checked_mul(1_000_000).is_some());
        assert!((edge + 1).checked_mul(1_000_000).is_none());
        for n in [edge - 1, edge, edge + 1] {
            assert_eq!(mul_div(n, 1_000_000, 1_000_000), n);
            assert_eq!(mul_div(-n, 1_000_000, 1_000_000), -n);
        }
        assert_eq!(mul_div(edge + 1, 1_000_000, hz), 92_233_720_368);
        // A counter read before `start` gives negative microseconds, truncated toward 0.
        assert_eq!(mul_div(-hz, 1_000_000, hz), -1_000_000);
        assert_eq!(mul_div(-150, 1_000_000, hz), -1);
        assert_eq!(mul_div(-(edge + 1), 1_000_000, hz), -92_233_720_368);
    }

    /// Recomputes one line of the reference file. `a` holds its arguments and `want`
    /// its results, all as 64-bit patterns.
    fn eval(name: &str, a: &[u64], want: &[u64]) -> Vec<u64> {
        let f = |i: usize| f64::from_bits(a.get(i).copied().unwrap_or(0));
        let v = |i: usize| CD3 {
            x: f(i),
            y: f(i + 1),
            z: f(i + 2),
        };
        let bits = |d: CD3| vec![{ d.x }.to_bits(), { d.y }.to_bits(), { d.z }.to_bits()];
        let (d1, d2, mut r) = (v(0), if a.len() >= 6 { v(3) } else { v(0) }, v(0));
        // SAFETY: every pointer is to one of the three vectors above.
        unsafe {
            match name {
                "D3Norm" => vec![d3_norm(&d1).to_bits()],
                "D3NormSqr" => vec![d3_norm_sqr(&d1).to_bits()],
                "D3Dist" => vec![d3_dist(&d1, &d2).to_bits()],
                "D3DistSqr" => vec![d3_dist_sqr(&d1, &d2).to_bits()],
                "D3Dot" => vec![d3_dot(&d1, &d2).to_bits()],
                "D3Unit" => (d3_unit(&mut r), bits(r)).1,
                "D3Copy" => (d3_equ(&mut r, 1.0, 2.0, 3.0), d3_copy(&mut r, &d1), bits(r)).2,
                "D3Equ" => (d3_equ(&mut r, f(0), f(1), f(2)), bits(r)).1,
                "D3Zero" => (d3_zero(&mut r), bits(r)).1,
                "D3Mul" => (d3_mul(&mut r, f(3), &d1), bits(r)).1,
                "D3Div" => (d3_div(&mut r, &d1, f(3)), bits(r)).1,
                "D3MulEqu" => (d3_mul_equ(&mut r, f(3)), bits(r)).1,
                "D3DivEqu" => (d3_div_equ(&mut r, f(3)), bits(r)).1,
                "D3Cross" => (d3_cross(&mut r, &d1, &d2), bits(r)).1,
                "D3CrossA" => (d3_cross(&mut r, &raw const r, &d2), bits(r)).1,
                "D3CrossB" => (r = d2, d3_cross(&mut r, &d1, &raw const r), bits(r)).2,
                "D3Add" => (d3_add(&mut r, &d1, &d2), bits(r)).1,
                "D3Sub" => (d3_sub(&mut r, &d1, &d2), bits(r)).1,
                "D3AddEqu" => (d3_add_equ(&mut r, &d2), bits(r)).1,
                "D3SubEqu" => (d3_sub_equ(&mut r, &d2), bits(r)).1,
                "Sqr" => vec![sqr(f(0)).to_bits()],
                "Sign" => vec![sign(f(0)).to_bits()],
                "Trunc" => vec![trunc(f(0)).to_bits()],
                "Exp" => vec![exp(f(0)).to_bits()],
                "Log2" => vec![log2(f(0)).to_bits()],
                "Ln" => vec![ln(f(0)).to_bits()],
                "Arg" => vec![arg(f(0), f(1)).to_bits()],
                "Pow" => vec![pow(f(0), f(1)).to_bits()],
                "Min" => vec![min(f(0), f(1)).to_bits()],
                "Max" => vec![max(f(0), f(1)).to_bits()],
                "Clamp" => vec![clamp(f(0), f(1), f(2)).to_bits()],
                "FloorU64" => vec![floor_u64(a[0], a[1])],
                "CeilU64" => vec![ceil_u64(a[0], a[1])],
                "RoundI64" => vec![round_i64(a[0] as i64, a[1] as i64) as u64],
                "CeilI64" => vec![ceil_i64(a[0] as i64, a[1] as i64) as u64],
                _ => eval_state(name, a, want),
            }
        }
    }

    /// The lines about the random numbers and the x87 control and status words.
    fn eval_state(name: &str, a: &[u64], want: &[u64]) -> Vec<u64> {
        let mut s = a.first().copied().unwrap_or(0) as i64;
        let res = match name {
            "RandI16" => rand_i16(&mut s, None) as u64,
            "RandU16" => rand_u16(&mut s, None) as u64,
            "RandI32" => rand_i32(&mut s, None) as u64,
            "RandU32" => rand_u32(&mut s, None) as u64,
            "RandI64" => rand_i64(&mut s, None) as u64,
            "RandU64" => rand_u64(&mut s, None),
            "Rand" => rand(&mut s, None).to_bits(),
            "Seed" => {
                let (mut rs, mut flags) = (0x55, 1);
                let res = seed(&mut rs, &mut flags, s, 99) as u64;
                assert_eq!(flags & 1, 1);
                return vec![res, rs as u64, (flags >> TASKf_NONTIMER_RAND) as u64 & 1];
            }
            "Seed0" => {
                let (mut rs, mut flags) = (5, u32::MAX);
                assert_eq!(seed(&mut rs, &mut flags, 0, 3), 6);
                return vec![(flags >> TASKf_NONTIMER_RAND) as u64 & 1];
            }
            // The control word of the reference machine, loaded and read back.
            "Fldcw" | "Fstcw" => {
                let old = fstcw();
                fldcw(want[0] as u16);
                let cw = fstcw();
                fldcw(old);
                return vec![cw as u64];
            }
            "Fstsw" => {
                fclex();
                return vec![fstsw() as u64 & 0xFF];
            }
            _ => panic!("{name}"),
        };
        vec![res, s as u64]
    }

    /// Every line of `tests/ref/Math.txt`, printed on the reference machine by
    /// `tools/scripts/probes/MathRef.HC`, is `name(arguments)=results`.
    #[test]
    fn reference() {
        let nums = |s: &str| -> Vec<u64> {
            let hex = |t| u64::from_str_radix(t, 16).unwrap();
            s.split(',').filter(|t| !t.is_empty()).map(hex).collect()
        };
        let mut lines = 0;
        for line in include_str!("../tests/ref/Math.txt").lines() {
            let (call, want) = line.split_once(")=").unwrap();
            let (name, args) = call.split_once('(').unwrap();
            let (args, want) = (nums(args), nums(want));
            let got = eval(name, &args, &want);
            // The original computes in x87 extended precision, this code in SSE2 (decision 3),
            // so the vector results may differ in the last bits. F2XM1 with an operand out
            // of range is undefined: QEMU gives the default NaN, a real processor does not.
            // A result that overflowed (the largest double, or infinite) must overflow here
            // too, but its sign is the host's: Pow(0.5, -(2^63+2048)) is negative on a Linux
            // CI host and positive on the reference machine and on Windows hosts (#200).
            let float = name.starts_with("D3") || name == "Exp" || name == "Pow";
            let close = |(g, w): (&u64, &u64)| {
                let same = g == w;
                let (g, w) = (f64::from_bits(*g), f64::from_bits(*w));
                let overflow = w.abs() >= f64::MAX && g.abs() >= f64::MAX;
                same || float && (w.is_nan() || overflow || ((g - w) / w).abs() < 1e-13)
            };
            assert!(
                got.len() == want.len() && got.iter().zip(&want).all(close),
                "{line} {got:x?}"
            );
            lines += 1;
        }
        assert_eq!(lines, 4538);
    }

    #[test]
    fn time_stamp_enters_unless_seeded() {
        let (mut a, mut b) = (7, 7);
        assert_eq!(
            rand_i64(&mut a, Some(0x1234)),
            rand_i64(&mut b, None) ^ 0x1234
        );
        assert_eq!(a, b ^ 0x1234);
    }
}
