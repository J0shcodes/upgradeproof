//! Test-side access to the vesting example adapter (see `upgradeproof-examples`).
#![allow(dead_code)]
pub use upgradeproof_examples::vesting::*;

pub fn adapter() -> VestingAdapter {
    VestingAdapter { current: crate::common::wasm("vesting_v1") }
}
