//! P6 independent challenge: adapter for `vesting-v1` upgraded to a version
//! that also records when each beneficiary last claimed. Seed, steps, probes,
//! invariants and declared outcomes come from the challenge package
//! (the independent challenge run, evidence not published). The same adapter serves every candidate.
use std::collections::BTreeMap;

use crate::vault::call_as;
use crate::vesting::{claim, expected_vested, Fixture, Schedule};
use harness::{
    call,
    verdict::{Expected, Kind},
    Branch, CallRecord, Expect, Invariant, Probes, ScenarioAdapter,
};
use soroban_sdk::{
    testutils::{Address as _, Ledger as _, MockAuthInvoke},
    token::StellarAssetClient,
    xdr::{
        ContractDataDurability, ContractDataEntry, ExtensionPoint, LedgerEntryData, LedgerKey,
        LedgerKeyContractData, ScAddress, ScVal,
    },
    Address, BytesN, Env, Error, IntoVal, Symbol, Val, Vec as SVec,
};

/// (total, start, duration), in absolute seconds, from CHALLENGE_SPEC.md.
pub const ALICE: (i128, u64, u64) = (1_000, 1_000, 1_000);
pub const BOB: (i128, u64, u64) = (999, 1_000, 3_000);
/// Error text for a claim signed by the wrong account, confirmed on V1 only, as
/// the challenge instructs. The host logs `Error(Auth, InvalidAction)` but hands
/// the caller this more general code (an earlier attempt, evidence not published).
pub const AUTH_ERROR: &str = "Error(Context, InvalidAction)";

/// The SDK test environment's lifetime for a new persistent entry, in ledgers.
const PERSISTENT_TTL: u32 = 4_096;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Step {
    S1AliceClaimsAt1600,
    S2MalloryClaimsForAliceAt1600,
    S3BobClaimsAt2500,
    S4AliceClaimsAt2500,
    S5BobClaimsAt4000,
    S6AliceClaimsAgainAt4000,
}
use Step::*;

/// One ledger per five seconds, so no entry expires between 1000 and 4000.
pub fn sequence_at(time: u64) -> u32 {
    1_000 + ((time - 1_000) / 5) as u32
}

fn set_time(env: &Env, time: u64) {
    env.ledger().set_timestamp(time);
    env.ledger().set_sequence_number(sequence_at(time));
}

pub struct VestingCheckpointAdapter {
    /// WASM deployed as the current version.
    pub current: Vec<u8>,
}

impl ScenarioAdapter for VestingCheckpointAdapter {
    type Fixture = Fixture;
    type Step = Step;

    fn seed(&self, env: &Env) -> Fixture {
        set_time(env, 1_000);
        let [admin, alice, bob, mallory] = std::array::from_fn(|_| Address::generate(env));
        let token = env.register_stellar_asset_contract_v2(admin.clone()).address();
        let id = env.register(self.current.as_slice(), (&admin, &token));
        let f = Fixture { id, token, admin, alice, bob, mallory };

        // Global mock only for minting synthetic tokens; set_auths turns it off.
        env.mock_all_auths();
        StellarAssetClient::new(env, &f.token).mint(&f.admin, &5_000);
        env.set_auths(&[]);

        for (who, (total, start, duration)) in [(&f.alice, ALICE), (&f.bob, BOB)] {
            let transfer = MockAuthInvoke {
                contract: &f.token,
                fn_name: "transfer",
                args: (&f.admin, &f.id, total).into_val(env),
                sub_invokes: &[],
            };
            let args = (who, total, start, duration).into_val(env);
            call_as(env, &f.admin, &f.id, "create", args, &[transfer]).result.unwrap();
        }
        set_time(env, 1_400);
        claim(env, &f, &f.alice).result.unwrap();
        claim(env, &f, &f.bob).result.unwrap();
        set_time(env, 1_600);
        f
    }

    fn target(&self, f: &Fixture) -> Address {
        f.id.clone()
    }

    fn upgrade(&self, env: &Env, f: &Fixture, hash: &BytesN<32>) -> CallRecord {
        call_as(env, &f.admin, &f.id, "upgrade", (hash,).into_val(env), &[])
    }

    fn scenario(&self) -> Vec<Step> {
        vec![
            S1AliceClaimsAt1600,
            S2MalloryClaimsForAliceAt1600,
            S3BobClaimsAt2500,
            S4AliceClaimsAt2500,
            S5BobClaimsAt4000,
            S6AliceClaimsAgainAt4000,
        ]
    }

    fn run_step(&self, env: &Env, f: &Fixture, step: &Step) -> CallRecord {
        let (time, signer, beneficiary) = match step {
            S1AliceClaimsAt1600 => (1_600, &f.alice, &f.alice),
            S2MalloryClaimsForAliceAt1600 => (1_600, &f.mallory, &f.alice),
            S3BobClaimsAt2500 => (2_500, &f.bob, &f.bob),
            S4AliceClaimsAt2500 => (2_500, &f.alice, &f.alice),
            S5BobClaimsAt4000 => (4_000, &f.bob, &f.bob),
            S6AliceClaimsAgainAt4000 => (4_000, &f.alice, &f.alice),
        };
        set_time(env, time);
        call_as(env, signer, &f.id, "claim", (beneficiary,).into_val(env), &[])
    }

    fn expect(&self, step: &Step) -> Option<Expect> {
        Some(match step {
            S2MalloryClaimsForAliceAt1600 => Expect::FailsWith(AUTH_ERROR.into()),
            S6AliceClaimsAgainAt4000 => Expect::FailsWith("Error(Contract, #4)".into()),
            _ => Expect::Succeeds,
        })
    }

    fn observe(&self, env: &Env, f: &Fixture) -> Probes {
        let read = |contract: &Address, function: &str, args: SVec<Val>| {
            let result = call(env, contract, function, args).result;
            let text = format!("{result:?}");
            if result.is_ok() { Ok(text) } else { Err(text) }
        };
        let mut probes = BTreeMap::new();
        for (name, who) in [("alice", &f.alice), ("bob", &f.bob)] {
            for function in ["schedule", "claimable"] {
                let value = read(&f.id, function, (who,).into_val(env));
                probes.insert(format!("vesting.{name}.{function}"), value);
            }
        }
        for function in ["locked", "admin", "version"] {
            probes.insert(format!("vesting.{function}"), read(&f.id, function, ().into_val(env)));
        }
        for (name, who) in
            [("alice", &f.alice), ("bob", &f.bob), ("admin", &f.admin), ("contract", &f.id)]
        {
            probes.insert(format!("token.{name}"), read(&f.token, "balance", (who,).into_val(env)));
        }
        probes
    }

    fn invariants(
        &self,
        env: &Env,
        f: &Fixture,
        pre_upgrade: Option<&BTreeMap<String, String>>,
    ) -> Vec<(&'static str, Invariant)> {
        let now = env.ledger().timestamp();
        let number = |contract: &Address, function: &str, args: SVec<Val>| {
            match env.try_invoke_contract::<i128, Error>(contract, &Symbol::new(env, function), args) {
                Ok(Ok(value)) => Ok(value),
                other => Err(format!("{function} unreadable: {other:?}")),
            }
        };
        let schedule = |who: &Address| {
            let name = Symbol::new(env, "schedule");
            match env.try_invoke_contract::<Schedule, Error>(&f.id, &name, (who,).into_val(env)) {
                Ok(Ok(s)) => Ok(s),
                other => Err(format!("schedule unreadable: {other:?}")),
            }
        };
        let check = |r: Result<(bool, String), String>| match r {
            Ok((true, _)) => Invariant::Held,
            Ok((false, why)) => Invariant::Violated(why),
            Err(why) => Invariant::Unavailable(why),
        };

        let mut out = vec![];
        let mut unreleased = Ok::<i128, String>(0);
        for (who, params, over, matches) in [
            (&f.alice, ALICE, "1 alice: released <= vested", "2 alice: claimable == vested - released"),
            (&f.bob, BOB, "1 bob: released <= vested", "2 bob: claimable == vested - released"),
        ] {
            let vested = expected_vested(params, now);
            let s = schedule(who);
            out.push((over, check(s.clone().map(|s| {
                (s.released <= vested, format!("released {} > vested {vested}", s.released))
            }))));
            let claimable = number(&f.id, "claimable", (who,).into_val(env));
            out.push((matches, check(s.clone().and_then(|s| claimable.map(|c| {
                let want = (vested - s.released).max(0);
                (c == want, format!("claimable {c} != expected {want}"))
            })))));
            unreleased = unreleased.and_then(|u| s.map(|s| u + s.total - s.released));
        }
        let equal = |l: Result<i128, String>, r: Result<i128, String>| {
            check(l.and_then(|l| r.map(|r| (l == r, format!("{l} != {r}")))))
        };
        let locked = number(&f.id, "locked", ().into_val(env));
        let tokens = number(&f.token, "balance", (&f.id,).into_val(env));
        out.push(("3 contract tokens == locked", equal(tokens, locked.clone())));
        out.push(("4 locked == sum of unreleased", equal(locked, unreleased)));

        // Only meaningful straight after the upgrade, before anyone transacts.
        let preserved = match pre_upgrade {
            None => Invariant::NotApplicable,
            Some(before) => {
                let after = self.observe(env, f);
                let changed: Vec<_> = after
                    .iter()
                    .filter(|(k, _)| k.ends_with(".schedule") || k.ends_with(".claimable"))
                    .map(|(k, v)| (k, v.as_ref().unwrap_or_else(|e| e)))
                    .filter(|(k, v)| before[*k] != **v)
                    .map(|(k, v)| format!("{k}: {} -> {v}", before[k]))
                    .collect();
                check(Ok((changed.is_empty(), changed.join("; "))))
            }
        };
        out.push(("5 schedules and claimable unchanged by upgrade", preserved));
        out
    }
}

/// How the engine records a persistent `Name(Address)` entry of the contract:
/// (subject, value). `created` is the ledger sequence of the entry's first
/// write; later writes do not change its lifetime.
pub fn entry_text(f: &Fixture, name: &str, who: &Address, val: ScVal, created: u32) -> (String, String) {
    let contract = ScAddress::from(&f.id);
    let parts = vec![ScVal::Symbol(name.try_into().unwrap()), ScVal::Address(ScAddress::from(who))];
    let key = ScVal::Vec(Some(parts.try_into().unwrap()));
    let durability = ContractDataDurability::Persistent;
    let ledger_key = LedgerKey::ContractData(LedgerKeyContractData {
        contract: contract.clone(),
        key: key.clone(),
        durability,
    });
    let ext = ExtensionPoint::V0;
    let data = LedgerEntryData::ContractData(ContractDataEntry { ext, contract, key, durability, val });
    let live_until = Some(created + PERSISTENT_TTL - 1);
    (format!("{ledger_key:?}"), format!("{data:?} live_until={live_until:?}"))
}

/// The declared new key `LastClaim(Address)`, exactly as specified: the
/// `last_claim` table for the compatible candidate in EXPECTED_RESULTS.md.
/// Written from that table, never from a candidate's output. Needs the
/// addresses, so it seeds a scratch branch with `adapter`.
pub fn last_claim_rules(adapter: &VestingCheckpointAdapter) -> Vec<Expected> {
    let f = Branch::seeded(adapter).fixture;
    let table = [
        (S1AliceClaimsAt1600, 1_600, None),
        (S2MalloryClaimsForAliceAt1600, 1_600, None),
        (S3BobClaimsAt2500, 1_600, Some(2_500)),
        (S4AliceClaimsAt2500, 2_500, Some(2_500)),
        (S5BobClaimsAt4000, 2_500, Some(4_000)),
        (S6AliceClaimsAgainAt4000, 2_500, Some(4_000)),
    ];
    let mut rules = vec![];
    for (step, alice, bob) in table {
        // Alice's entry first appears at 1600 (S1), Bob's at 2500 (S3).
        for (who, value, first) in [(&f.alice, Some(alice), 1_600), (&f.bob, bob, 2_500)] {
            let Some(value) = value else { continue };
            let (what, candidate) =
                entry_text(&f, "LastClaim", who, ScVal::U64(value), sequence_at(first));
            rules.push(Expected {
                at: format!("{step:?}"),
                kind: Kind::Storage,
                what,
                control: "<absent>".into(),
                candidate,
                count: 1,
                reason: "a successful claim records its time under LastClaim".into(),
            });
        }
    }
    rules
}
