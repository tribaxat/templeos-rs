//! HolyC compiler. Builds for the host (tests) and for the `no_std` kernel.
#![no_std]
extern crate alloc;

pub mod ast;
pub mod exp;
pub mod lex;
pub mod prs;
pub mod source;
pub mod stmt;
pub mod sym;
