//! Disposable, one-shot Eve guest. Only the explicit live build trusts public roots.
#![cfg_attr(not(test), no_std, no_main)]
extern crate alloc;
use klib::{agent, model};
#[cfg(test)]
#[allow(
    dead_code,
    reason = "Host checks exercise the installed registration format"
)]
#[path = "../../apps/chatgpt/account.rs"]
mod account;
#[allow(dead_code, reason = "This test only sends the fixed text probe")]
#[path = "../../apps/chatgpt/response.rs"]
mod response;
const LIVE: bool = cfg!(siwc_live);
#[cfg(not(test))]
mod guest;
#[path = "../../apps/chatgpt/oauth.rs"]
mod oauth;
#[cfg(not(test))]
#[path = "../../sdk/tos.rs"]
mod tos;
mod turn;
#[path = "../../apps/chatgpt/wire.rs"]
mod wire;
type Result<T> = core::result::Result<T, &'static str>;

#[cfg(not(test))]
fn main() -> u32 {
    guest::run()
}
