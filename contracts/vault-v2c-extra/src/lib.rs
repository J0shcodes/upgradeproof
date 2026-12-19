//! X4 fixture: vault-v2c-event plus one UNRELATED change (`version` returns 2),
//! which must not slip through with the intended event. Local use only.
#![no_std]
use soroban_sdk::{
    contract, contracterror, contractevent, contractimpl, contracttype, token, Address, BytesN,
    ContractExecutable, Env,
};

#[contracttype]
pub enum DataKey {
    Admin,
    Token,
    Liabilities,
    Balance(Address),
}

/// The one intended change: deposits now announce themselves.
#[contractevent]
pub struct Deposited {
    #[topic]
    pub holder: Address,
    pub amount: i128,
    pub balance: i128,
}

#[contracterror]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum VaultError {
    InvalidAmount = 1,
    InsufficientBalance = 2,
}

#[contract]
pub struct Vault;

#[contractimpl]
impl Vault {
    /// Runs once at deployment. Upgrades never run it again.
    pub fn __constructor(env: Env, admin: Address, token: Address) {
        let store = env.storage().instance();
        store.set(&DataKey::Admin, &admin);
        store.set(&DataKey::Token, &token);
        store.set(&DataKey::Liabilities, &0i128);
    }

    pub fn deposit(env: Env, from: Address, amount: i128) -> Result<i128, VaultError> {
        from.require_auth();
        if amount <= 0 {
            return Err(VaultError::InvalidAmount);
        }
        token_client(&env).transfer(&from, &env.current_contract_address(), &amount);
        let balance = read_balance(&env, &from) + amount;
        write_balance(&env, &from, balance);
        write_liabilities(&env, read_liabilities(&env) + amount);
        Deposited { holder: from, amount, balance }.publish(&env);
        Ok(balance)
    }

    pub fn withdraw(env: Env, to: Address, amount: i128) -> Result<i128, VaultError> {
        to.require_auth();
        if amount <= 0 {
            return Err(VaultError::InvalidAmount);
        }
        let balance = read_balance(&env, &to) - amount;
        if balance < 0 {
            return Err(VaultError::InsufficientBalance);
        }
        write_balance(&env, &to, balance);
        write_liabilities(&env, read_liabilities(&env) - amount);
        token_client(&env).transfer(&env.current_contract_address(), &to, &amount);
        Ok(balance)
    }

    pub fn balance(env: Env, who: Address) -> i128 {
        read_balance(&env, &who)
    }

    pub fn liabilities(env: Env) -> i128 {
        read_liabilities(&env)
    }

    pub fn admin(env: Env) -> Address {
        env.storage().instance().get(&DataKey::Admin).unwrap()
    }

    pub fn version(_env: Env) -> u32 {
        2
    }

    /// Admin-only, in-place upgrade. The WASM must already be uploaded.
    pub fn upgrade(env: Env, new_wasm_hash: BytesN<32>) {
        Self::admin(env.clone()).require_auth();
        env.deployer()
            .update_current_contract(ContractExecutable::Wasm(new_wasm_hash));
    }
}

fn token_client(env: &Env) -> token::TokenClient<'_> {
    let id: Address = env.storage().instance().get(&DataKey::Token).unwrap();
    token::TokenClient::new(env, &id)
}

fn read_balance(env: &Env, who: &Address) -> i128 {
    let key = DataKey::Balance(who.clone());
    env.storage().persistent().get(&key).unwrap_or(0)
}

fn write_balance(env: &Env, who: &Address, amount: i128) {
    let key = DataKey::Balance(who.clone());
    env.storage().persistent().set(&key, &amount);
}

fn read_liabilities(env: &Env) -> i128 {
    env.storage()
        .instance()
        .get(&DataKey::Liabilities)
        .unwrap_or(0)
}

fn write_liabilities(env: &Env, amount: i128) {
    env.storage().instance().set(&DataKey::Liabilities, &amount);
}
