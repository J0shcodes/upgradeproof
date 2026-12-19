//! X3: a removed authorization check must be detected. Two separate claims:
//!  - recorded: what the contract ASKED for, under permissive mocking;
//!  - enforced: what happens to a caller WITHOUT the right approval, no mocking.
mod common;

use common::{adapter, auth_error, call_as, names, print, wasm, Vault, VaultAdapter};
use harness::{call, diff, rehearse, Branch, CallRecord};
use soroban_sdk::{testutils::MockAuthInvoke, Address, IntoVal, Val, Vec as SVec};

const AMOUNT: i128 = 80;

/// Existing V1 state, then (for a candidate) the genuine in-place upgrade.
/// The caller contract is added to every branch alike.
fn branch<'a>(a: &'a VaultAdapter, candidate: Option<&str>) -> (Branch<'a, VaultAdapter>, Address) {
    let b = Branch::seeded(a);
    let caller = b.env.register(wasm("vault_caller").as_slice(), ());
    if let Some(name) = candidate {
        b.upgrade(&wasm(name)).result.unwrap();
    }
    (b, caller)
}

/// Bob's withdrawal, made directly or through the caller contract.
fn target<'a>(
    b: &Branch<VaultAdapter>,
    caller: &'a Address,
    nested: bool,
) -> (Address, &'a str, SVec<Val>) {
    let v = &b.fixture;
    if nested {
        (caller.clone(), "exit", (&v.id, &v.bob, AMOUNT).into_val(&b.env))
    } else {
        (v.id.clone(), "withdraw", (&v.bob, AMOUNT).into_val(&b.env))
    }
}

#[test]
fn rehearsal_reports_the_missing_requirement() {
    let report = rehearse(&adapter(), &wasm("vault_v2b_auth"));
    print(&report);
    let flagged: Vec<_> = report.iter().filter(|c| !c.auth.is_empty()).collect();
    assert_eq!(flagged.len(), 1);
    assert!(flagged[0].at.starts_with("BobWithdraws"));
    // Nothing else reveals it: state, results and invariants all look healthy.
    for c in &report[1..] {
        assert_eq!(names(&c.observable), ["vault.version"], "{}", c.at);
        assert!(c.events.is_empty() && c.execution.is_empty() && c.invariants.is_empty(), "{}", c.at);
    }
}

#[test]
fn recorded_requirements_direct_and_nested() {
    let a = adapter();
    for nested in [false, true] {
        let record = |candidate: Option<&str>| {
            let (b, caller) = branch(&a, candidate);
            let (contract, function, args) = target(&b, &caller, nested);
            b.env.mock_all_auths();
            let r = call(&b.env, &contract, function, args);
            b.env.set_auths(&[]);
            assert!(r.result.is_ok());
            r
        };
        let v1 = record(None);
        let compatible = record(Some("vault_v2_compat"));
        let broken = record(Some("vault_v2b_auth"));
        println!("nested={nested}\n V1 {:#?}\n V2-B {:#?}", v1.auths, broken.auths);

        assert_eq!(v1, compatible, "positive control");
        assert_eq!((&v1.result, &v1.events), (&broken.result, &broken.events));
        let withdraw = |r: &CallRecord| r.auths.iter().any(|l| l.contains("Symbol(withdraw)"));
        assert!(withdraw(&v1) && !withdraw(&broken));
        // Nested: the outer requirement survives and only the inner one is gone.
        let outer = |r: &CallRecord| r.auths.iter().any(|l| l.contains("Symbol(exit)"));
        assert_eq!((outer(&v1), outer(&broken)), (nested, nested));
    }
}

#[test]
fn enforced_unauthorized_withdrawal() {
    let a = adapter();
    type Signer = fn(&Vault) -> Option<&Address>;
    let signers: [(&str, Signer); 3] = [
        ("bob (holder)", |v| Some(&v.bob)),
        ("mallory", |v| Some(&v.mallory)),
        ("no credentials", |_| None),
    ];
    let mut before = None;
    let mut after = None;
    for (label, candidate, holder_only) in [
        ("V1", None, true),
        ("V2-compatible", Some("vault_v2_compat"), true),
        ("V2-B", Some("vault_v2b_auth"), false),
    ] {
        for (who, signer) in signers {
            let (b, caller) = branch(&a, candidate);
            let v = &b.fixture;
            // Same funds and state every time, apart from the version number.
            let mut start = b.observe().probes;
            start.remove("vault.version");
            assert_eq!(before.get_or_insert(start.clone()), &start);
            assert_eq!(auth_error(&b.env), None);

            let (contract, function, args) = target(&b, &caller, false);
            let r = match signer(v) {
                Some(s) => call_as(&b.env, s, &contract, function, args, &[]),
                None => call(&b.env, &contract, function, args),
            };
            let reason = auth_error(&b.env);
            println!("{label:13} {who:14} -> {:?}, auth failure logged: {}", r.result, reason.is_some());

            let allowed = !holder_only || who.starts_with("bob");
            assert_eq!(r.result.is_ok(), allowed);
            assert_eq!(reason.is_none(), allowed);
            let mut end = b.observe().probes;
            end.remove("vault.version");
            if allowed {
                // Funds really moved, exactly as in an authorized withdrawal.
                assert_eq!(after.get_or_insert(end.clone()), &end);
                let d = diff(&start, &end);
                assert_eq!(names(&d), ["token.bob", "token.vault", "vault.bob", "vault.liabilities"]);
            } else {
                assert_eq!(end, start);
            }
        }
    }
}

/// Bob approves the outer call only, not the withdrawal inside it.
#[test]
fn enforced_nested_withdrawal() {
    let a = adapter();
    for (label, candidate, inner_approved, allowed) in [
        ("V1", None, true, true),
        ("V1", None, false, false),
        ("V2-B", Some("vault_v2b_auth"), false, true),
    ] {
        let (b, caller) = branch(&a, candidate);
        let v = &b.fixture;
        let (contract, function, args) = target(&b, &caller, true);
        let inner = [MockAuthInvoke {
            contract: &v.id,
            fn_name: "withdraw",
            args: (&v.bob, AMOUNT).into_val(&b.env),
            sub_invokes: &[],
        }];
        let approved = if inner_approved { &inner[..] } else { &[] };
        assert_eq!(auth_error(&b.env), None);
        let r = call_as(&b.env, &v.bob, &contract, function, args, approved);
        let reason = auth_error(&b.env);
        println!("{label} inner approved={inner_approved} -> {:?}, auth failure logged: {}", r.result, reason.is_some());
        assert_eq!((r.result.is_ok(), reason.is_none()), (allowed, allowed));
    }
}

/// V2-B has one defect only: other guards still work.
#[test]
fn other_guards_still_work_on_the_broken_version() {
    let a = adapter();
    for (signer, allowed) in [("mallory", false), ("admin", true)] {
        let (b, _) = branch(&a, Some("vault_v2b_auth"));
        let v = &b.fixture;
        let hash = b.env.deployer().upload_contract_wasm(wasm("vault_v1").as_slice());
        let code = b.executable();
        let who = if allowed { &v.admin } else { &v.mallory };
        let r = call_as(&b.env, who, &v.id, "upgrade", (&hash,).into_val(&b.env), &[]);
        println!("V2-B upgrade by {signer} -> {:?}", r.result);
        assert_eq!((r.result.is_ok(), b.executable() != code), (allowed, allowed));
        assert_eq!(auth_error(&b.env).is_none(), allowed);
    }
    let (b, _) = branch(&a, Some("vault_v2b_auth"));
    let v = &b.fixture;
    let over = call(&b.env, &v.id, "withdraw", (&v.bob, 10_000i128).into_val(&b.env));
    println!("V2-B overdraw -> {:?}", over.result);
    assert_eq!(over.result, Err("Error(Contract, #2)".into()));
    let deposit = call(&b.env, &v.id, "deposit", (&v.bob, 10i128).into_val(&b.env));
    println!("V2-B deposit without credentials -> {:?}", deposit.result);
    assert!(deposit.result.is_err() && auth_error(&b.env).is_some());
}
