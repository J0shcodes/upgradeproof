//! X3 fixture: calls `withdraw` on a vault for a user, to create nested
//! authorization. Synthetic test use only.
#![no_std]
use soroban_sdk::{contract, contractimpl, Address, Env, IntoVal, Symbol};

#[contract]
pub struct Caller;

#[contractimpl]
impl Caller {
    pub fn exit(env: Env, vault: Address, who: Address, amount: i128) -> i128 {
        who.require_auth();
        let args = (who, amount).into_val(&env);
        env.invoke_contract(&vault, &Symbol::new(&env, "withdraw"), args)
    }
}
