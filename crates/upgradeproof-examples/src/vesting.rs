//! P1: vesting adapter. Everything vesting-specific lives here; the core
//! (`harness`) is used unchanged. Runs built WASM only.
use std::collections::BTreeMap;

use crate::vault::call_as;
use harness::{call, CallRecord, Expect, Invariant, Probes, ScenarioAdapter};
use soroban_sdk::{
    contracttype,
    testutils::{Address as _, Ledger as _, MockAuthInvoke},
    token::{StellarAssetClient, TokenClient},
    Address, BytesN, Env, Error, IntoVal, Symbol, Val, Vec as SVec,
};

pub const T0: u64 = 1_800_000_000;

/// The adapter's own copy of each schedule: (total, start, duration). Used to
/// compute expected vesting independently of the contract's formula.
pub const ALICE: (i128, u64, u64) = (1_000, T0, 1_000);
pub const BOB: (i128, u64, u64) = (600, T0 + 200, 800);

/// Mirror of the contract's stored schedule, for decoding reads. Same field
/// names, so the same on-ledger encoding.
#[contracttype]
#[derive(Clone, Debug, PartialEq)]
pub struct Schedule {
    pub total: i128,
    pub start: u64,
    pub duration: u64,
    pub released: i128,
}

/// Linear vesting, written from the P1 specification (A1), not from the contract.
pub fn expected_vested((total, start, duration): (i128, u64, u64), now: u64) -> i128 {
    if now <= start {
        0
    } else if now >= start + duration {
        total
    } else {
        total * (now - start) as i128 / duration as i128
    }
}

/// Moves both clocks the same way: timestamp T0 + offset, sequence 1000 + offset / 5.
pub fn set_time(env: &Env, offset: u64) {
    env.ledger().set_timestamp(T0 + offset);
    env.ledger().set_sequence_number(1_000 + (offset / 5) as u32);
}

pub struct VestingAdapter {
    /// WASM deployed as the current version.
    pub current: Vec<u8>,
}

pub struct Fixture {
    pub id: Address,
    pub token: Address,
    pub admin: Address,
    pub alice: Address,
    pub bob: Address,
    pub mallory: Address,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Who {
    Alice,
    Bob,
}

/// (step number, beneficiary, seconds after T0). The number keeps checkpoint
/// names unique when the same claim repeats.
#[derive(Debug)]
pub struct Claim(pub u8, pub Who, pub u64);

impl Fixture {
    pub fn who(&self, w: Who) -> &Address {
        match w {
            Who::Alice => &self.alice,
            Who::Bob => &self.bob,
        }
    }
}

pub fn claim(env: &Env, f: &Fixture, who: &Address) -> CallRecord {
    call_as(env, who, &f.id, "claim", (who,).into_val(env), &[])
}

fn create(env: &Env, f: &Fixture, who: &Address, (total, start, duration): (i128, u64, u64)) {
    let transfer = MockAuthInvoke {
        contract: &f.token,
        fn_name: "transfer",
        args: (&f.admin, &f.id, total).into_val(env),
        sub_invokes: &[],
    };
    let args = (who, total, start, duration).into_val(env);
    call_as(env, &f.admin, &f.id, "create", args, &[transfer]).result.unwrap();
}

impl ScenarioAdapter for VestingAdapter {
    type Fixture = Fixture;
    type Step = Claim;

    fn seed(&self, env: &Env) -> Fixture {
        set_time(env, 0);
        let [admin, alice, bob, mallory] = std::array::from_fn(|_| Address::generate(env));
        let token = env.register_stellar_asset_contract_v2(admin.clone()).address();
        let id = env.register(self.current.as_slice(), (&admin, &token));
        let f = Fixture { id, token, admin, alice, bob, mallory };

        // Global mock only for minting synthetic tokens; set_auths turns it off.
        env.mock_all_auths();
        StellarAssetClient::new(env, &f.token).mint(&f.admin, &2_000);
        env.set_auths(&[]);

        // Existing state is created by V1's own code, not written directly.
        create(env, &f, &f.alice, ALICE);
        create(env, &f, &f.bob, BOB);
        set_time(env, 250);
        claim(env, &f, &f.alice).result.unwrap();

        // Time passes before the upgrade.
        set_time(env, 500);
        f
    }

    fn target(&self, f: &Fixture) -> Address {
        f.id.clone()
    }

    fn upgrade(&self, env: &Env, f: &Fixture, hash: &BytesN<32>) -> CallRecord {
        call_as(env, &f.admin, &f.id, "upgrade", (hash,).into_val(env), &[])
    }

    fn scenario(&self) -> Vec<Claim> {
        vec![
            Claim(1, Who::Alice, 600),
            Claim(2, Who::Bob, 600),
            Claim(3, Who::Alice, 600),
            Claim(4, Who::Alice, 1_200),
            Claim(5, Who::Bob, 1_200),
        ]
    }

    fn run_step(&self, env: &Env, f: &Fixture, Claim(_, who, at): &Claim) -> CallRecord {
        set_time(env, *at);
        claim(env, f, f.who(*who))
    }

    /// Declared outcomes (P2): only step 3, a repeat claim, is meant to fail.
    fn expect(&self, Claim(n, _, _): &Claim) -> Option<Expect> {
        Some(match n {
            3 => Expect::FailsWith("Error(Contract, #4)".into()),
            _ => Expect::Succeeds,
        })
    }

    fn observe(&self, env: &Env, f: &Fixture) -> Probes {
        let read = |function: &str, args: SVec<Val>| {
            let result = call(env, &f.id, function, args).result;
            let text = format!("{result:?}");
            if result.is_ok() { Ok(text) } else { Err(text) }
        };
        let token = TokenClient::new(env, &f.token);
        let mut probes = BTreeMap::new();
        for (name, who) in [("alice", &f.alice), ("bob", &f.bob)] {
            probes.insert(format!("vesting.{name}.schedule"), read("schedule", (who,).into_val(env)));
            probes.insert(format!("vesting.{name}.claimable"), read("claimable", (who,).into_val(env)));
            probes.insert(format!("token.{name}"), Ok(token.balance(who).to_string()));
        }
        probes.insert("vesting.locked".into(), read("locked", ().into_val(env)));
        probes.insert("vesting.admin".into(), read("admin", ().into_val(env)));
        probes.insert("vesting.version".into(), read("version", ().into_val(env)));
        probes.insert("token.contract".into(), Ok(token.balance(&f.id).to_string()));
        probes.insert("token.admin".into(), Ok(token.balance(&f.admin).to_string()));
        probes.insert("ledger.timestamp".into(), Ok(env.ledger().timestamp().to_string()));
        probes
    }

    fn invariants(
        &self,
        env: &Env,
        f: &Fixture,
        pre_upgrade: Option<&BTreeMap<String, String>>,
    ) -> Vec<(&'static str, Invariant)> {
        let now = env.ledger().timestamp();
        let schedule = |who: &Address| {
            env.try_invoke_contract::<Schedule, Error>(
                &f.id,
                &Symbol::new(env, "schedule"),
                (who,).into_val(env),
            )
            .map_err(|e| format!("schedule unreadable: {e:?}"))
            .and_then(|r| r.map_err(|e| format!("schedule undecodable: {e:?}")))
        };
        let number = |function: &str, args: SVec<Val>| {
            match env.try_invoke_contract::<i128, Error>(&f.id, &Symbol::new(env, function), args) {
                Ok(Ok(value)) => Ok(value),
                other => Err(format!("{function} unreadable: {other:?}")),
            }
        };
        let check = |ok: bool, why: String| if ok { Invariant::Held } else { Invariant::Violated(why) };

        let mut out = vec![];
        let mut unreleased = Ok(0i128);
        for (who, params, over, matches) in [
            (&f.alice, ALICE, "alice: no over-release", "alice: claimable matches schedule"),
            (&f.bob, BOB, "bob: no over-release", "bob: claimable matches schedule"),
        ] {
            let expected = expected_vested(params, now);
            match (schedule(who), number("claimable", (who,).into_val(env))) {
                (Ok(s), Ok(claimable)) => {
                    out.push((over, check(
                        s.released <= expected,
                        format!("released {} > expected vested {expected}", s.released),
                    )));
                    let want = (expected - s.released).max(0);
                    out.push((matches, check(
                        claimable == want,
                        format!("claimable {claimable} != expected {want}"),
                    )));
                    unreleased = unreleased.map(|u| u + s.total - s.released);
                }
                (Err(e), _) | (_, Err(e)) => {
                    out.push((over, Invariant::Unavailable(e.clone())));
                    out.push((matches, Invariant::Unavailable(e.clone())));
                    unreleased = Err(e);
                }
            }
        }

        let tokens = TokenClient::new(env, &f.token).balance(&f.id);
        let locked = number("locked", ().into_val(env));
        let equal = |left: Result<i128, String>, right: &Result<i128, String>| match (&left, right) {
            (Ok(l), Ok(r)) => check(l == r, format!("{l} != {r}")),
            (Err(e), _) | (_, Err(e)) => Invariant::Unavailable(e.clone()),
        };
        out.push(("tokens == locked", equal(Ok(tokens), &locked)));
        // The fixture has exactly two beneficiaries, so this sum is complete.
        out.push(("locked == unreleased", equal(unreleased, &locked)));

        // Only meaningful straight after the upgrade, before anyone transacts.
        let preserved = match pre_upgrade {
            None => Invariant::NotApplicable,
            Some(before) => {
                let now = self.observe(env, f);
                let keys = [
                    "vesting.alice.schedule",
                    "vesting.bob.schedule",
                    "vesting.alice.claimable",
                    "vesting.bob.claimable",
                ];
                let changed: Vec<_> = keys
                    .into_iter()
                    .map(|k| (k, now[k].as_ref().unwrap_or_else(|e| e)))
                    .filter(|(k, now)| before[*k] != **now)
                    .map(|(k, now)| format!("{k}: {} -> {now}", before[k]))
                    .collect();
                check(changed.is_empty(), changed.join("; "))
            }
        };
        out.push(("schedules preserved", preserved));
        out
    }
}
