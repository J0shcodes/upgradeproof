use super::*;
use soroban_sdk::{testutils::Address as _, Address, Env};

#[test]
fn testutils_smoke() {
    let env = Env::default();
    let id = env.register(Smoke, ());
    let client = SmokeClient::new(&env, &id);
    let who = Address::generate(&env);

    // No mocks and no credentials: the authorized call must be rejected.
    assert!(client.try_put(&who, &5).is_err());
    assert_eq!(client.get(&who), 0);

    env.mock_all_auths();
    client.put(&who, &5);
    // auths() reflects the last invocation only, so read it immediately.
    assert_eq!(env.auths().len(), 1);
    assert_eq!(client.get(&who), 5);

    // Snapshot round trip into an independent Env.
    let copy = Env::from_snapshot(env.to_snapshot());
    assert_eq!(copy.to_ledger_snapshot().protocol_version, 30);
}
