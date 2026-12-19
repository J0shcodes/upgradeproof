//! Vault example adapter. Everything vault-specific lives here; the core
//! (`harness`) knows nothing about it. Runs built WASM only.
use std::collections::BTreeMap;

use harness::{call, CallRecord, Expect, Invariant, Probes, ScenarioAdapter};
use soroban_sdk::{
    testutils::{Address as _, Ledger as _, MockAuth, MockAuthInvoke},
    token::{StellarAssetClient, TokenClient},
    Address, BytesN, Env, Error, IntoVal, Symbol, Val, Vec as SVec,
};

pub struct VaultAdapter {
    /// WASM deployed as the current version.
    pub current: Vec<u8>,
    /// Run the candidate's `migrate` entrypoint straight after its upgrade.
    pub migrates: bool,
}

pub struct Vault {
    pub id: Address,
    pub token: Address,
    pub admin: Address,
    pub alice: Address,
    pub bob: Address,
    pub mallory: Address,
}

#[derive(Debug)]
pub enum Step {
    AliceDeposits(i128),
    BobWithdraws(i128),
    BobOverdraws(i128),
}

/// Call with credentials from `signer` for exactly this call and nothing else.
pub fn call_as(
    env: &Env,
    signer: &Address,
    contract: &Address,
    function: &str,
    args: SVec<Val>,
    sub_invokes: &[MockAuthInvoke],
) -> CallRecord {
    env.mock_auths(&[MockAuth {
        address: signer,
        invoke: &MockAuthInvoke {
            contract,
            fn_name: function,
            args: args.clone(),
            sub_invokes,
        },
    }]);
    let record = call(env, contract, function, args);
    env.set_auths(&[]);
    record
}

pub fn deposit(env: &Env, v: &Vault, who: &Address, amount: i128) -> CallRecord {
    let transfer = MockAuthInvoke {
        contract: &v.token,
        fn_name: "transfer",
        args: (who, &v.id, amount).into_val(env),
        sub_invokes: &[],
    };
    let args = (who, amount).into_val(env);
    call_as(env, who, &v.id, "deposit", args, &[transfer])
}

pub fn withdraw(env: &Env, v: &Vault, who: &Address, amount: i128) -> CallRecord {
    call_as(env, who, &v.id, "withdraw", (who, amount).into_val(env), &[])
}

impl ScenarioAdapter for VaultAdapter {
    type Fixture = Vault;
    type Step = Step;

    fn seed(&self, env: &Env) -> Vault {
        env.ledger().set_sequence_number(1_000);
        env.ledger().set_timestamp(1_800_000_000);
        let [admin, alice, bob, mallory] = std::array::from_fn(|_| Address::generate(env));
        let token = env
            .register_stellar_asset_contract_v2(admin.clone())
            .address();
        let id = env.register(self.current.as_slice(), (&admin, &token));
        let v = Vault { id, token, admin, alice, bob, mallory };

        // Global mock only for minting synthetic tokens; set_auths turns it off.
        env.mock_all_auths();
        let mint = StellarAssetClient::new(env, &v.token);
        mint.mint(&v.alice, &1_000);
        mint.mint(&v.bob, &1_000);
        env.set_auths(&[]);

        // Existing state is created by V1's own code, not written directly.
        deposit(env, &v, &v.alice, 500).result.unwrap();
        deposit(env, &v, &v.bob, 200).result.unwrap();

        // Time passes before the upgrade.
        env.ledger().set_sequence_number(1_100);
        env.ledger().set_timestamp(1_800_000_500);
        v
    }

    /// Optional one-off migration (admin approves), run in the candidate only.
    fn migrate(&self, env: &Env, v: &Vault) -> Option<CallRecord> {
        self.migrates.then(|| call_as(env, &v.admin, &v.id, "migrate", ().into_val(env), &[]))
    }

    fn target(&self, v: &Vault) -> Address {
        v.id.clone()
    }

    fn upgrade(&self, env: &Env, v: &Vault, hash: &BytesN<32>) -> CallRecord {
        call_as(env, &v.admin, &v.id, "upgrade", (hash,).into_val(env), &[])
    }

    fn scenario(&self) -> Vec<Step> {
        vec![Step::AliceDeposits(50), Step::BobWithdraws(80), Step::BobOverdraws(10_000)]
    }

    fn run_step(&self, env: &Env, v: &Vault, step: &Step) -> CallRecord {
        match step {
            Step::AliceDeposits(n) => deposit(env, v, &v.alice, *n),
            Step::BobWithdraws(n) | Step::BobOverdraws(n) => withdraw(env, v, &v.bob, *n),
        }
    }

    /// Declared outcomes (P2): only the overdraw is meant to fail.
    fn expect(&self, step: &Step) -> Option<Expect> {
        Some(match step {
            Step::AliceDeposits(_) | Step::BobWithdraws(_) => Expect::Succeeds,
            Step::BobOverdraws(_) => Expect::FailsWith("Error(Contract, #2)".into()),
        })
    }

    fn observe(&self, env: &Env, v: &Vault) -> Probes {
        let read = |f: &str, args: SVec<Val>| {
            let result = call(env, &v.id, f, args).result;
            let text = format!("{result:?}");
            if result.is_ok() { Ok(text) } else { Err(text) }
        };
        let token = TokenClient::new(env, &v.token);
        BTreeMap::from([
            ("vault.alice".into(), read("balance", (&v.alice,).into_val(env))),
            ("vault.bob".into(), read("balance", (&v.bob,).into_val(env))),
            ("vault.liabilities".into(), read("liabilities", ().into_val(env))),
            ("vault.admin".into(), read("admin", ().into_val(env))),
            ("vault.version".into(), read("version", ().into_val(env))),
            ("token.vault".into(), Ok(token.balance(&v.id).to_string())),
            ("token.alice".into(), Ok(token.balance(&v.alice).to_string())),
            ("token.bob".into(), Ok(token.balance(&v.bob).to_string())),
            ("ledger".into(), Ok(env.ledger().sequence().to_string())),
        ])
    }

    fn invariants(
        &self,
        env: &Env,
        v: &Vault,
        pre_upgrade: Option<&BTreeMap<String, String>>,
    ) -> Vec<(&'static str, Invariant)> {
        let read = |f: &str, args: SVec<Val>| match env
            .try_invoke_contract::<i128, Error>(&v.id, &Symbol::new(env, f), args)
        {
            Ok(Ok(value)) => Ok(value),
            other => Err(format!("{f} unreadable: {other:?}")),
        };
        let equal = |left: Result<i128, String>, right: Result<i128, String>| match (left, right) {
            (Ok(l), Ok(r)) if l == r => Invariant::Held,
            (Ok(l), Ok(r)) => Invariant::Violated(format!("{l} != {r}")),
            (Err(e), _) | (_, Err(e)) => Invariant::Unavailable(e),
        };
        let liabilities = || read("liabilities", ().into_val(env));
        let tokens = TokenClient::new(env, &v.token).balance(&v.id);
        // The fixture has exactly two holders, so their sum is meaningful.
        let holders = [&v.alice, &v.bob]
            .into_iter()
            .map(|who| read("balance", (who,).into_val(env)))
            .sum::<Result<i128, String>>();

        // Only meaningful straight after the upgrade, before anyone transacts.
        let preserved = match pre_upgrade {
            None => Invariant::NotApplicable,
            Some(before) => {
                let now = self.observe(env, v);
                let lost: Vec<_> = ["vault.alice", "vault.bob"]
                    .into_iter()
                    .map(|k| (k, now[k].as_ref().unwrap_or_else(|e| e)))
                    .filter(|(k, now)| before[*k] != **now)
                    .map(|(k, now)| format!("{k}: {} -> {now}", before[k]))
                    .collect();
                if lost.is_empty() { Invariant::Held } else { Invariant::Violated(lost.join("; ")) }
            }
        };
        vec![
            ("existing balances preserved", preserved),
            ("vault tokens == liabilities", equal(Ok(tokens), liabilities())),
            ("sum of holders == liabilities", equal(holders, liabilities())),
        ]
    }
}

/// The exact expected-change rule for `vault-v2c-event`: one `deposited` event
/// on Alice's first deposit, with this topic, payload and count. Written from
/// the specification of the change (as in X4), not copied from output. Needs
/// the vault's address, so it seeds a scratch branch with `adapter`.
pub fn deposited_event_rule(adapter: &VaultAdapter) -> harness::verdict::Expected {
    use harness::verdict::{Expected, Kind};
    use soroban_sdk::xdr::{
        ContractEvent, ContractEventBody, ContractEventType, ContractEventV0, ContractId,
        ExtensionPoint, Int128Parts, ScAddress, ScMap, ScMapEntry, ScVal,
    };
    let b = harness::Branch::seeded(adapter);
    let ScAddress::Contract(ContractId(vault)) = ScAddress::from(&b.fixture.id) else {
        panic!("the vault is a contract")
    };
    let int = |n: u64| ScVal::I128(Int128Parts { hi: 0, lo: n });
    let symbol = |s: &str| ScVal::Symbol(s.try_into().unwrap());
    let field = |k: &str, n| ScMapEntry { key: symbol(k), val: int(n) };
    let holder = ScVal::Address(ScAddress::from(&b.fixture.alice));
    let event = ContractEvent {
        ext: ExtensionPoint::V0,
        contract_id: Some(ContractId(vault)),
        type_: ContractEventType::Contract,
        body: ContractEventBody::V0(ContractEventV0 {
            topics: vec![symbol("deposited"), holder].try_into().unwrap(),
            data: ScVal::Map(Some(ScMap(
                vec![field("amount", 50), field("balance", 550)].try_into().unwrap(),
            ))),
        }),
    };
    Expected {
        at: "AliceDeposits(50)".into(),
        kind: Kind::Event,
        what: "event added".into(),
        control: "<absent>".into(),
        candidate: harness::event_text(&event),
        count: 1,
        reason: "V2-C announces each deposit".into(),
    }
}
