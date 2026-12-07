//! HolyC compiler. Builds for the host (tests) and for the `no_std` kernel.
#![no_std]
extern crate alloc;

pub mod asm;
pub mod ast;
pub mod codegen;
pub mod enc;
pub mod exp;
pub mod lex;
pub mod prs;
pub mod run;
pub mod source;
pub mod stmt;
pub mod svc;
pub mod sym;
pub mod uasm;
