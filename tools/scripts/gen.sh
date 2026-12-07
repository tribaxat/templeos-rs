#!/bin/sh
# Regenerates the checked-in generated Rust: klib/src/hc.rs and kernel/src/exports.rs.
# The generator is built from klib, so its output goes through target/ first.
set -e
export MSYS_NO_PATHCONV=1 MSYS2_ARG_CONV_EXCL="*"
cd "$(dirname "$0")/../.."
cargo run -q -p hcbindgen -- extracted/TempleOS /Kernel/KernelA.HH > target/hc.rs
mv target/hc.rs klib/src/hc.rs
cargo run -q -p hcbindgen -- exports extracted/TempleOS kernel/exports.txt > target/exports.rs
mv target/exports.rs kernel/src/exports.rs
