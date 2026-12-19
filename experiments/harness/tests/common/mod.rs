//! Test-side helpers. The vault adapter itself lives in `upgradeproof-examples`.
#![allow(dead_code)]
pub use upgradeproof_examples::vault::*;

use harness::{diagnostics, Checkpoint};
use soroban_sdk::Env;

pub fn wasm(name: &str) -> Vec<u8> {
    let path = format!(
        "{}/../../target/wasm32v1-none/release/{name}.wasm",
        env!("CARGO_MANIFEST_DIR")
    );
    std::fs::read(&path).unwrap_or_else(|e| panic!("{path}: {e}; run experiments/x1.sh"))
}

pub fn adapter() -> VaultAdapter {
    VaultAdapter { current: wasm("vault_v1"), migrates: false }
}

pub fn print(report: &[Checkpoint]) {
    for c in report {
        println!("== {} (raw ledger differences: {})", c.at, c.raw_ledger.len());
        for (key, control, candidate) in &c.raw_ledger {
            let side = |v: &str| if v == "<absent>" { "absent" } else { "present" };
            println!("  raw: {key} [control {}, candidate {}]", side(control), side(candidate));
        }
        for (label, list) in [
            ("observable", &c.observable),
            ("event", &c.events),
            ("execution", &c.execution),
            ("auth", &c.auth),
        ] {
            for (what, control, candidate) in list {
                println!("  {label}: {what}\n    control   {control}\n    candidate {candidate}");
            }
        }
        for reason in &c.not_compared {
            println!("  not compared: {reason}");
        }
        for (name, result) in &c.invariants {
            println!("  invariant: {name}: {result:?}");
        }
    }
}

pub fn names<'a>(list: &'a [(String, String, String)]) -> Vec<&'a str> {
    list.iter().map(|(what, _, _)| what.as_str()).collect()
}

/// The host's stated reason for an authorization failure, if it logged one.
pub fn auth_error(env: &Env) -> Option<String> {
    let logs = diagnostics(env);
    logs.into_iter().find(|l| l.contains("Error(Auth, InvalidAction)"))
}
