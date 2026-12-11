//! Built in the guest by `build` in `test_ad17_local.py` (`ad17.float`, #459): floating-point
//! values passed between functions and into the LLVM-built sysroot (`fmod`, 128-bit
//! conversions, `floor`, `ceil`, `trunc`, `fma`), which uses the soft-float ABI. It exits with
//! one bit set per wrong result, 0 when every result is right.
#![no_std]
#![no_main]
#![feature(core_float_math)]

mod tos;

use core::f64::math as m;
use core::hint::black_box as b;

#[inline(never)]
fn rem(x: f64, y: f64) -> f64 {
    x % y
}

#[inline(never)]
fn remf(x: f32, y: f32) -> f32 {
    x % y
}

#[inline(never)]
fn pair(x: f32, y: f64) -> (f64, f64) {
    (y * 2.0, x as f64)
}

fn main() -> u32 {
    let x = b(-2.5f64);
    let checks = [
        rem(b(7.5), 2.0) == 1.5,
        remf(b(7.5), 2.0) == 1.5,
        b(1u128 << 70) as f64 == 1180591620717411303424.0,
        b(-3.0e20f64) as i128 == -300000000000000000000,
        pair(b(2.5), 4.0) == (8.0, 2.5),
        m::floor(x) == -3.0 && m::ceil(x) == -2.0 && m::trunc(x) == -2.0,
        m::mul_add(x, 2.0, 1.0) == -4.0 && core::f32::math::floor(b(2.5f32)) == 2.0,
    ];
    let bad = (0..checks.len()).filter(|&i| !checks[i]).fold(0, |a, i| a | 1 << i);
    tos::stdout(if bad == 0 { b"float ok\n" } else { b"float wrong\n" });
    bad
}
