#![no_std]
use soroban_sdk::{contract, contractimpl, Address, Env};

#[contract]
pub struct Smoke;

#[contractimpl]
impl Smoke {
    pub fn put(env: Env, who: Address, amount: i128) {
        who.require_auth();
        env.storage().persistent().set(&who, &amount);
    }
    pub fn get(env: Env, who: Address) -> i128 {
        env.storage().persistent().get(&who).unwrap_or(0)
    }
}

#[cfg(test)]
mod test;
