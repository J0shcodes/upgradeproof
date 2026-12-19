//! X2: an upgrade that misreads existing balances must be detected, and a
//! compatible upgrade must not be flagged. Both go through the same `rehearse`.
mod common;

use common::{adapter, names, print, wasm, VaultAdapter};
use harness::{diff, rehearse, Branch, Invariant, ScenarioAdapter};

#[test]
fn positive_control_compatible_upgrade_is_clean() {
    let report = rehearse(&adapter(), &wasm("vault_v2_compat"));
    print(&report);
    assert!(report[0].raw_ledger.is_empty() && report[0].observable.is_empty());
    for c in &report[1..] {
        assert_eq!(names(&c.observable), ["vault.version"], "{}", c.at);
        assert!(c.auth.is_empty() && c.events.is_empty(), "{}", c.at);
        assert!(c.execution.is_empty() && c.invariants.is_empty(), "{}", c.at);
    }
}

#[test]
fn state_regression_is_detected() {
    let report = rehearse(&adapter(), &wasm("vault_v2a_state"));
    print(&report);
    assert!(report[0].observable.is_empty() && report[0].invariants.is_empty());

    // Straight after the upgrade, before any transaction.
    let after = &report[1];
    assert_eq!(names(&after.observable), ["vault.alice", "vault.bob", "vault.version"]);
    let violated: Vec<_> = after.invariants.iter().map(|(name, _)| *name).collect();
    assert_eq!(violated, ["existing balances preserved", "sum of holders == liabilities"]);
    assert!(after.invariants.iter().all(|(_, i)| matches!(i, Invariant::Violated(_))));
    // The old balance entries themselves are untouched: no raw difference.
    assert!(!after.raw_ledger.iter().any(|(key, _, _)| key.contains("Balance")));

    // Replay: one holder can no longer withdraw.
    let blocked: Vec<_> = report.iter().filter(|c| !c.execution.is_empty()).collect();
    assert_eq!(blocked.len(), 1);
    assert!(blocked[0].at.starts_with("BobWithdraws"));
}

/// The same broken WASM deployed fresh behaves like V1, so testing the new
/// version on its own would not reveal the problem.
#[test]
fn fresh_deployment_hides_the_regression() {
    let (v1, broken) = (adapter(), VaultAdapter { current: wasm("vault_v2a_state"), migrates: false });
    let (old, new) = (Branch::seeded(&v1), Branch::seeded(&broken));
    let same = |at: &str| {
        let d = diff(&old.observe().probes, &new.observe().probes);
        assert_eq!(names(&d), ["vault.version"], "{at}");
        for (name, i) in broken.invariants(&new.env, &new.fixture, None) {
            assert!(matches!(i, Invariant::Held | Invariant::NotApplicable), "{at}: {name} {i:?}");
        }
    };
    same("after setup");
    for step in v1.scenario() {
        let (a, b) = (old.run_step(&step), new.run_step(&step));
        println!("{step:?}: V1 {:?} | fresh V2-A {:?}", a.result, b.result);
        assert_eq!(a.result, b.result);
        same(&format!("{step:?}"));
    }
}
