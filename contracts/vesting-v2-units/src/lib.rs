//! P1 fixture: DEFECTIVE candidate, local only, never deploy. vesting-v2-compat plus
//! one defect: the ledger time is taken as milliseconds, but existing schedules
//! were stored in seconds, so every existing schedule looks fully vested.
#![no_std]
use soroban_sdk::{
    contract, contracterror, contractimpl, contracttype, token, Address, BytesN,
    ContractExecutable, Env,
};

#[contracttype]
pub enum DataKey {
    Admin,
    Token,
    Locked,
    Schedule(Address),
}

/// Times are ledger timestamps in seconds.
#[contracttype]
#[derive(Clone, Debug, PartialEq)]
pub struct Schedule {
    pub total: i128,
    pub start: u64,
    pub duration: u64,
    pub released: i128,
}

#[contracterror]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum VestingError {
    InvalidSchedule = 1,
    ScheduleExists = 2,
    NoSchedule = 3,
    NothingToClaim = 4,
}

#[contract]
pub struct Vesting;

#[contractimpl]
impl Vesting {
    /// Runs once at deployment. Upgrades never run it again.
    pub fn __constructor(env: Env, admin: Address, token: Address) {
        let store = env.storage().instance();
        store.set(&DataKey::Admin, &admin);
        store.set(&DataKey::Token, &token);
        store.set(&DataKey::Locked, &0i128);
    }

    /// Admin funds a new schedule for `beneficiary`.
    pub fn create(
        env: Env,
        beneficiary: Address,
        total: i128,
        start: u64,
        duration: u64,
    ) -> Result<(), VestingError> {
        let admin = Self::admin(env.clone());
        admin.require_auth();
        if total <= 0 || duration == 0 {
            return Err(VestingError::InvalidSchedule);
        }
        let key = DataKey::Schedule(beneficiary);
        if env.storage().persistent().has(&key) {
            return Err(VestingError::ScheduleExists);
        }
        token_client(&env).transfer(&admin, &env.current_contract_address(), &total);
        let schedule = Schedule { total, start, duration, released: 0 };
        env.storage().persistent().set(&key, &schedule);
        write_locked(&env, read_locked(&env) + total);
        Ok(())
    }

    /// Pays out everything vested and not yet released.
    pub fn claim(env: Env, beneficiary: Address) -> Result<i128, VestingError> {
        beneficiary.require_auth();
        let key = DataKey::Schedule(beneficiary.clone());
        let mut schedule: Schedule = env
            .storage()
            .persistent()
            .get(&key)
            .ok_or(VestingError::NoSchedule)?;
        let amount = vested(&env, &schedule) - schedule.released;
        if amount <= 0 {
            return Err(VestingError::NothingToClaim);
        }
        schedule.released += amount;
        env.storage().persistent().set(&key, &schedule);
        write_locked(&env, read_locked(&env) - amount);
        token_client(&env).transfer(&env.current_contract_address(), &beneficiary, &amount);
        Ok(amount)
    }

    pub fn claimable(env: Env, beneficiary: Address) -> i128 {
        let key = DataKey::Schedule(beneficiary);
        match env.storage().persistent().get::<_, Schedule>(&key) {
            Some(s) => (vested(&env, &s) - s.released).max(0),
            None => 0,
        }
    }

    pub fn schedule(env: Env, beneficiary: Address) -> Result<Schedule, VestingError> {
        let key = DataKey::Schedule(beneficiary);
        env.storage().persistent().get(&key).ok_or(VestingError::NoSchedule)
    }

    pub fn locked(env: Env) -> i128 {
        read_locked(&env)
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

/// Linear vesting between `start` and `start + duration`.
fn vested(env: &Env, s: &Schedule) -> i128 {
    let now = env.ledger().timestamp() * 1000; // DEFECT: assumes milliseconds
    if now <= s.start {
        0
    } else if now >= s.start + s.duration {
        s.total
    } else {
        s.total * (now - s.start) as i128 / s.duration as i128
    }
}

fn token_client(env: &Env) -> token::TokenClient<'_> {
    let id: Address = env.storage().instance().get(&DataKey::Token).unwrap();
    token::TokenClient::new(env, &id)
}

fn read_locked(env: &Env) -> i128 {
    env.storage().instance().get(&DataKey::Locked).unwrap_or(0)
}

fn write_locked(env: &Env, amount: i128) {
    env.storage().instance().set(&DataKey::Locked, &amount);
}
