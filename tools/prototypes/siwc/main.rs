//! Disposable, one-shot Eve guest. Only the explicit live build trusts public roots.
#![cfg_attr(not(test), no_std, no_main)]
extern crate alloc;
#[cfg(not(test))]
mod guest;
mod oauth;
#[cfg(not(test))]
#[path = "../../sdk/tos.rs"]
mod tos;
mod turn;
mod wire;
#[cfg(not(test))]
use guest::Check;
type Result<T> = core::result::Result<T, &'static str>;

#[cfg(not(test))]
fn main() -> u32 {
    guest::run()
}
