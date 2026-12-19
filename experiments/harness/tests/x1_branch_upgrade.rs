//! X1: equivalent existing state, genuine in-place upgrade, branch isolation.
//! Runs built WASM only. Use experiments/x1.sh, which builds it first.
mod common;

use common::{adapter, call_as, deposit, wasm, Step, Vault};
use harness::{call, diagnostics, diff, Branch, ScenarioAdapter};
use soroban_sdk::{Address, Env, IntoVal, Val, Vec as SVec};

fn changed(d: &[(String, String, String)]) -> Vec<&str> {
    d.iter().map(|(k, _, _)| k.as_str()).collect()
}

#[test]
fn upgrade_preserves_existing_state_and_control_is_isolated() {
    let (a, v2) = (adapter(), wasm("vault_v2_compat"));
    let control = Branch::seeded(&a);
    let candidate = Branch::seeded(&a);

    // Equivalence is checked, not assumed: same IDs, probes and full ledger.
    assert_eq!(format!("{:?}", control.fixture.id), format!("{:?}", candidate.fixture.id));
    let before = candidate.observe();
    let control_before = control.observe();
    assert_eq!(control_before, before);
    println!("PRE-STATE (both branches): {:#?}", before.probes);
    println!("executable before: {}", candidate.executable());
    // Compare against independently stated values, not only branch to branch.
    for (probe, value) in [("vault.alice", "500"), ("vault.bob", "200"), ("vault.liabilities", "700")] {
        assert!(before.probes[probe].contains(&format!("lo: {value} ")), "{}", before.probes[probe]);
    }
    assert_eq!(before.probes["token.vault"], "700");

    // Upgrade the candidate only.
    let v1_hash = candidate.executable();
    let record = candidate.upgrade(&v2);
    println!("upgrade: {:?}\nrecorded auth: {:#?}", record.result, record.auths);
    record.result.unwrap();
    println!("executable after:  {}", candidate.executable());
    assert_ne!(candidate.executable(), v1_hash);
    assert_eq!(control.executable(), v1_hash);

    // Existing data is still readable; only `version` changed.
    let after = candidate.observe();
    assert_eq!(changed(&diff(&before.probes, &after.probes)), ["vault.version"]);
    let ledger_diff = diff(&before.ledger, &after.ledger);
    println!("LEDGER DIFF across upgrade ({} entries):", ledger_diff.len());
    for (k, l, r) in &ledger_diff {
        println!("  key    {k}\n  before {l}\n  after  {r}");
    }

    // Mutate the candidate; the control must not move at all.
    deposit(&candidate.env, &candidate.fixture, &candidate.fixture.alice, 25).result.unwrap();
    assert_eq!(control.observe(), control_before);
    let mutated = diff(&after.probes, &candidate.observe().probes);
    println!("CANDIDATE MUTATION diff: {mutated:?}");
    assert_eq!(changed(&mutated), ["token.alice", "token.vault", "vault.alice", "vault.liabilities"]);
}

#[test]
fn identical_scenario_matches_on_fresh_branches() {
    let a = adapter();
    let control = Branch::seeded(&a);
    let candidate = Branch::seeded(&a);
    candidate.upgrade(&wasm("vault_v2_compat")).result.unwrap();
    for step in a.scenario() {
        let (c, n) = (control.run_step(&step), candidate.run_step(&step));
        println!("{step:?}\n  control   {:?}\n  candidate {:?}", c.result, n.result);
        println!("  recorded auth (candidate): {:#?}", n.auths);
        assert_eq!(c, n, "result, auth or events differ at {step:?}");
        assert_eq!(c.result.is_err(), matches!(step, Step::BobOverdraws(_)));
        let d = diff(&control.observe().probes, &candidate.observe().probes);
        assert_eq!(changed(&d), ["vault.version"], "after {step:?}");
    }
    println!("FINAL candidate: {:#?}", candidate.observe().probes);
}

#[test]
fn only_the_admin_can_upgrade() {
    let (a, v2) = (adapter(), wasm("vault_v2_compat"));
    let auth_error = |env: &Env| {
        let logs = diagnostics(env);
        logs.into_iter().find(|l| l.contains("Error(Auth, InvalidAction)"))
    };
    // None: no credentials. Some: valid credentials from that account.
    let attempts: [(&str, fn(&Vault) -> Option<&Address>, bool); 3] = [
        ("no credentials", |_| None, false),
        ("mallory", |v| Some(&v.mallory), false),
        ("admin", |v| Some(&v.admin), true),
    ];
    for (label, signer, allowed) in attempts {
        // Fresh branch each time, so a message cannot come from another attempt.
        let b = Branch::seeded(&a);
        let v = &b.fixture;
        let hash = b.env.deployer().upload_contract_wasm(v2.as_slice());
        let args: SVec<Val> = (&hash,).into_val(&b.env);
        let v1_hash = b.executable();
        assert_eq!(auth_error(&b.env), None);

        let record = match signer(v) {
            None => call(&b.env, &v.id, "upgrade", args),
            Some(who) => call_as(&b.env, who, &v.id, "upgrade", args, &[]),
        };
        // The returned error is generic, so check the host's stated reason too.
        let reason = auth_error(&b.env);
        println!("{label}: {:?}\n  host reason: {reason:?}", record.result);
        assert_eq!(record.result.is_ok(), allowed, "{label}");
        assert_eq!(reason.is_none(), allowed, "{label}");
        assert_eq!(b.executable() != v1_hash, allowed, "{label}");
    }
}
