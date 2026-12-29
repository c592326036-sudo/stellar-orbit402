#![no_std]

//! # Orbit402 — Delegated-Escrow AI Agent Payment Firewall on Stellar Soroban
//!
//! Enables autonomous AI agents to settle HTTP-402 invoices in any standard SEP-41 Stellar
//! asset (USDC SAC, native XLM SAC) **without ever holding the owner's master private key**.
//!
//! ## Security & Soroban Event Architecture
//! - **Anti-squatting isolated vaults**: funds are keyed by `(owner, agent)` so no third party
//!   can front-run or squat an agent's vault slot; owners retain unconditional custody via
//!   `withdraw` and `close_vault` (even when frozen or expired).
//! - **Deterministic 7-gate policy rails**: `VaultFrozen`, `VaultExpired`, `RecipientNotAllowed`,
//!   `InvoiceReplay`, `ExceedsPerTxLimit`, fixed-window `ExceedsDailyLimit` (`DAY_LEDGERS = 17_280`,
//!   ~24h at ~5s/ledger), and `InsufficientBalance`.
//! - **Persistent per-vault replay protection**: `DataKey::InvoiceUsed(owner, agent, invoice_hash)`
//!   is stored in persistent storage (archived on TTL expiry rather than deleted, preventing
//!   post-TTL replay) and preserved even if a vault is closed and recreated.
//! - **Auditability vs. atomic revert**: on Soroban, returning `Err(_)` or panicking rolls
//!   back all emitted events. `pay_invoice` therefore returns `PaymentOutcome::Blocked(reason)`
//!   without changing balances, spend or invoice locks. TTL renewals and `PolicyBlocked`
//!   commit on transaction success. Callers requiring a revert can invoke `pay_invoice_strict`.

use soroban_sdk::{
    contract, contracterror, contractevent, contractimpl, contracttype, token, Address, BytesN,
    Env, Vec,
};

/// Approximate number of Stellar ledgers in 24 hours (~5 seconds per ledger).
pub const DAY_LEDGERS: u32 = 17_280;

/// Upper bound on per-vault allowlist entries to keep Soroban CPU/footprint predictable.
pub const MAX_ALLOWLIST_LEN: u32 = 32;

/// Minimum remaining TTL threshold before extending persistent/instance storage (~7 days).
const TTL_THRESHOLD: u32 = 120_960;

/// Target TTL bump for persistent vault, invoice, and contract instance entries (~30 days).
const TTL_BUMP: u32 = 518_400;

/// Storage keys for persistent contract state.
#[contracttype]
#[derive(Clone)]
pub enum DataKey {
    Vault(Address, Address),
    InvoiceUsed(Address, Address, BytesN<32>),
}

/// Per-(owner, agent) delegated-escrow vault and spending policy.
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Vault {
    pub owner: Address,
    pub agent: Address,
    pub token: Address,
    pub balance: i128,
    pub max_per_tx: i128,
    pub daily_limit: i128,
    pub allowed_recipients: Vec<Address>,
    pub expiry_ledger: u32,
    pub frozen: bool,
    pub day_index: u32,
    pub daily_spent: i128,
}

/// Hard policy violation codes returned by `pay_invoice` and emitted via `PolicyBlocked`.
#[contracttype]
#[derive(Copy, Clone, Debug, Eq, PartialEq, PartialOrd, Ord)]
#[repr(u32)]
pub enum PolicyViolation {
    VaultFrozen = 1,
    VaultExpired = 2,
    RecipientNotAllowed = 3,
    InvoiceReplay = 4,
    ExceedsPerTxLimit = 5,
    ExceedsDailyLimit = 6,
    InsufficientBalance = 7,
}

/// Return value of `pay_invoice`, allowing Soroban to commit `PolicyBlocked` events
/// even when a policy denies payment without transferring any funds.
#[contracttype]
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum PaymentOutcome {
    Executed(i128),
    Blocked(PolicyViolation),
}

/// Contract error codes for invalid inputs, storage bounds, and `pay_invoice_strict`.
#[contracterror]
#[derive(Copy, Clone, Debug, Eq, PartialEq, PartialOrd, Ord)]
#[repr(u32)]
pub enum Error {
    VaultAlreadyExists = 1,
    VaultNotFound = 2,
    /// Reserved error code for off-chain/strict caller compatibility; on-chain authorization
    /// is enforced natively by Soroban host `Address::require_auth()`.
    Unauthorized = 3,
    InvalidAmount = 4,
    InvalidPolicy = 5,
    AllowlistFull = 6,
    Overflow = 7,
    VaultFrozen = 11,
    VaultExpired = 12,
    RecipientNotAllowed = 13,
    InvoiceReplay = 14,
    ExceedsPerTxLimit = 15,
    ExceedsDailyLimit = 16,
    InsufficientBalance = 17,
}

impl From<PolicyViolation> for Error {
    fn from(v: PolicyViolation) -> Self {
        match v {
            PolicyViolation::VaultFrozen => Error::VaultFrozen,
            PolicyViolation::VaultExpired => Error::VaultExpired,
            PolicyViolation::RecipientNotAllowed => Error::RecipientNotAllowed,
            PolicyViolation::InvoiceReplay => Error::InvoiceReplay,
            PolicyViolation::ExceedsPerTxLimit => Error::ExceedsPerTxLimit,
            PolicyViolation::ExceedsDailyLimit => Error::ExceedsDailyLimit,
            PolicyViolation::InsufficientBalance => Error::InsufficientBalance,
        }
    }
}

/// Emitted when an owner initializes a delegated-escrow agent vault.
#[contractevent]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct VaultCreated {
    #[topic]
    pub agent: Address,
    #[topic]
    pub owner: Address,
    pub token: Address,
    pub deposit: i128,
    pub max_per_tx: i128,
    pub daily_limit: i128,
    pub expiry_ledger: u32,
}

/// Emitted when an owner deposits additional tokens into an agent vault.
#[contractevent]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct VaultDeposited {
    #[topic]
    pub agent: Address,
    #[topic]
    pub owner: Address,
    pub amount: i128,
    pub new_balance: i128,
}

/// Emitted when an owner updates a vault's spending rails.
#[contractevent]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PolicyUpdated {
    #[topic]
    pub agent: Address,
    #[topic]
    pub owner: Address,
    pub max_per_tx: i128,
    pub daily_limit: i128,
    pub expiry_ledger: u32,
}

/// Emitted when an owner adds an approved vendor address to a vault allowlist.
#[contractevent]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RecipientAdded {
    #[topic]
    pub agent: Address,
    #[topic]
    pub owner: Address,
    pub recipient: Address,
}

/// Emitted when an owner revokes a vendor address from a vault allowlist.
#[contractevent]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RecipientRemoved {
    #[topic]
    pub agent: Address,
    #[topic]
    pub owner: Address,
    pub recipient: Address,
}

/// Emitted when an agent invoice payment passes every on-chain firewall check.
#[contractevent]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PaymentExecuted {
    #[topic]
    pub agent: Address,
    #[topic]
    pub recipient: Address,
    #[topic]
    pub invoice_hash: BytesN<32>,
    pub owner: Address,
    pub amount: i128,
    pub daily_spent: i128,
    pub remaining_balance: i128,
}

/// Emitted when the firewall blocks a payment attempt with zero balance movement.
#[contractevent]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PolicyBlocked {
    #[topic]
    pub agent: Address,
    #[topic]
    pub recipient: Address,
    #[topic]
    pub invoice_hash: BytesN<32>,
    pub owner: Address,
    pub amount: i128,
    pub reason: PolicyViolation,
}

/// Emitted when an owner toggles the emergency kill-switch on an agent vault.
#[contractevent]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct VaultFrozen {
    #[topic]
    pub agent: Address,
    #[topic]
    pub owner: Address,
    pub frozen: bool,
    pub ledger: u32,
}

/// Emitted when an owner withdraws escrowed tokens back to their own address.
#[contractevent]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct VaultWithdrawn {
    #[topic]
    pub agent: Address,
    #[topic]
    pub owner: Address,
    pub amount: i128,
    pub remaining_balance: i128,
}

/// Emitted when an owner closes a vault and reclaims any remaining escrowed balance.
#[contractevent]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct VaultClosed {
    #[topic]
    pub agent: Address,
    #[topic]
    pub owner: Address,
    pub reclaimed_amount: i128,
}

#[contract]
pub struct OrbitFirewall;

#[contractimpl]
impl OrbitFirewall {
    /// Creates a new isolated escrow vault keyed by `(owner, agent)` and funded by `owner`.
    #[allow(clippy::too_many_arguments)]
    pub fn create_vault(
        env: Env,
        owner: Address,
        agent: Address,
        token: Address,
        initial_deposit: i128,
        max_per_tx: i128,
        daily_limit: i128,
        allowed_recipients: Vec<Address>,
        expiry_ledger: u32,
    ) -> Result<(), Error> {
        owner.require_auth();

        let self_addr = env.current_contract_address();
        if owner == agent || agent == self_addr || owner == self_addr {
            return Err(Error::InvalidPolicy);
        }

        let key = DataKey::Vault(owner.clone(), agent.clone());
        if env.storage().persistent().has(&key) {
            return Err(Error::VaultAlreadyExists);
        }
        if initial_deposit < 0 {
            return Err(Error::InvalidAmount);
        }
        Self::validate_policy(&env, max_per_tx, daily_limit, expiry_ledger)?;
        if allowed_recipients.len() > MAX_ALLOWLIST_LEN {
            return Err(Error::AllowlistFull);
        }

        // Reject self-contract recipient (prevents self-transfer balance lockup) and duplicates
        // (prevents partial-revocation bypass on remove_recipient).
        let mut dedup_check: Vec<Address> = Vec::new(&env);
        for rec in allowed_recipients.iter() {
            if rec == self_addr || dedup_check.contains(&rec) {
                return Err(Error::InvalidPolicy);
            }
            dedup_check.push_back(rec);
        }

        let current_ledger = env.ledger().sequence();
        let vault = Vault {
            owner: owner.clone(),
            agent: agent.clone(),
            token: token.clone(),
            balance: initial_deposit,
            max_per_tx,
            daily_limit,
            allowed_recipients,
            expiry_ledger,
            frozen: false,
            day_index: current_ledger / DAY_LEDGERS,
            daily_spent: 0,
        };

        Self::save_vault(&env, &vault);
        Self::extend_instance_ttl(&env);

        if initial_deposit > 0 {
            let client = token::TokenClient::new(&env, &token);
            client.transfer(&owner, &self_addr, &initial_deposit);
        }

        VaultCreated {
            agent,
            owner,
            token,
            deposit: initial_deposit,
            max_per_tx,
            daily_limit,
            expiry_ledger,
        }
        .publish(&env);

        Ok(())
    }

    /// Deposits additional tokens into an existing `(owner, agent)` vault. Only `owner` may deposit.
    pub fn deposit(env: Env, owner: Address, agent: Address, amount: i128) -> Result<i128, Error> {
        owner.require_auth();
        if amount <= 0 {
            return Err(Error::InvalidAmount);
        }

        let mut vault = Self::load_vault_mut(&env, &owner, &agent)?;
        let new_balance = vault.balance.checked_add(amount).ok_or(Error::Overflow)?;
        vault.balance = new_balance;
        Self::save_vault(&env, &vault);
        Self::extend_instance_ttl(&env);

        let client = token::TokenClient::new(&env, &vault.token);
        client.transfer(&vault.owner, &env.current_contract_address(), &amount);

        VaultDeposited {
            agent,
            owner,
            amount,
            new_balance,
        }
        .publish(&env);

        Ok(new_balance)
    }

    /// Updates the vault's spending rails (`max_per_tx`, `daily_limit`, `expiry_ledger`).
    pub fn update_policy(
        env: Env,
        owner: Address,
        agent: Address,
        max_per_tx: i128,
        daily_limit: i128,
        expiry_ledger: u32,
    ) -> Result<(), Error> {
        owner.require_auth();
        let mut vault = Self::load_vault_mut(&env, &owner, &agent)?;

        Self::validate_policy(&env, max_per_tx, daily_limit, expiry_ledger)?;
        vault.max_per_tx = max_per_tx;
        vault.daily_limit = daily_limit;
        vault.expiry_ledger = expiry_ledger;

        Self::save_vault(&env, &vault);
        Self::extend_instance_ttl(&env);

        PolicyUpdated {
            agent,
            owner,
            max_per_tx,
            daily_limit,
            expiry_ledger,
        }
        .publish(&env);

        Ok(())
    }

    /// Adds a merchant/API address to the vault's strict recipient allowlist.
    pub fn add_recipient(
        env: Env,
        owner: Address,
        agent: Address,
        recipient: Address,
    ) -> Result<(), Error> {
        owner.require_auth();
        if recipient == env.current_contract_address() {
            return Err(Error::InvalidPolicy);
        }

        let mut vault = Self::load_vault_mut(&env, &owner, &agent)?;
        if !vault.allowed_recipients.contains(&recipient) {
            if vault.allowed_recipients.len() >= MAX_ALLOWLIST_LEN {
                return Err(Error::AllowlistFull);
            }
            vault.allowed_recipients.push_back(recipient.clone());
            Self::save_vault(&env, &vault);

            RecipientAdded {
                agent,
                owner,
                recipient,
            }
            .publish(&env);
        }
        // load_vault_mut also renews the vault when membership is unchanged.
        Self::extend_instance_ttl(&env);
        Ok(())
    }

    /// Removes a merchant/API address from the vault's recipient allowlist.
    pub fn remove_recipient(
        env: Env,
        owner: Address,
        agent: Address,
        recipient: Address,
    ) -> Result<bool, Error> {
        owner.require_auth();
        let mut vault = Self::load_vault_mut(&env, &owner, &agent)?;

        let mut removed = false;
        while let Some(idx) = vault.allowed_recipients.first_index_of(&recipient) {
            vault.allowed_recipients.remove(idx);
            removed = true;
        }
        if removed {
            Self::save_vault(&env, &vault);

            RecipientRemoved {
                agent,
                owner,
                recipient,
            }
            .publish(&env);
        }
        Self::extend_instance_ttl(&env);
        Ok(removed)
    }

    /// Instant owner kill-switch: immediately halts all future agent payouts.
    pub fn freeze(env: Env, owner: Address, agent: Address) -> Result<(), Error> {
        owner.require_auth();
        let mut vault = Self::load_vault_mut(&env, &owner, &agent)?;

        vault.frozen = true;
        Self::save_vault(&env, &vault);
        Self::extend_instance_ttl(&env);

        VaultFrozen {
            agent,
            owner,
            frozen: true,
            ledger: env.ledger().sequence(),
        }
        .publish(&env);

        Ok(())
    }

    /// Restores agent payouts after the owner reviews and resolves an incident.
    pub fn unfreeze(env: Env, owner: Address, agent: Address) -> Result<(), Error> {
        owner.require_auth();
        let mut vault = Self::load_vault_mut(&env, &owner, &agent)?;

        vault.frozen = false;
        Self::save_vault(&env, &vault);
        Self::extend_instance_ttl(&env);

        VaultFrozen {
            agent,
            owner,
            frozen: false,
            ledger: env.ledger().sequence(),
        }
        .publish(&env);

        Ok(())
    }

    /// Reclaims escrowed funds to the vault owner unconditionally (works while frozen or expired).
    pub fn withdraw(env: Env, owner: Address, agent: Address, amount: i128) -> Result<i128, Error> {
        owner.require_auth();
        if amount <= 0 {
            return Err(Error::InvalidAmount);
        }

        let mut vault = Self::load_vault_mut(&env, &owner, &agent)?;
        if amount > vault.balance {
            return Err(Error::InsufficientBalance);
        }

        let new_balance = vault.balance.checked_sub(amount).ok_or(Error::Overflow)?;
        vault.balance = new_balance;
        Self::save_vault(&env, &vault);
        Self::extend_instance_ttl(&env);

        let client = token::TokenClient::new(&env, &vault.token);
        client.transfer(&env.current_contract_address(), &vault.owner, &amount);

        VaultWithdrawn {
            agent,
            owner,
            amount,
            remaining_balance: new_balance,
        }
        .publish(&env);

        Ok(new_balance)
    }

    /// Closes a vault, reclaims any remaining balance to `owner`, and removes the vault entry
    /// while intentionally preserving `InvoiceUsed` replay locks in persistent storage.
    pub fn close_vault(env: Env, owner: Address, agent: Address) -> Result<i128, Error> {
        owner.require_auth();
        let vault = Self::load_vault_mut(&env, &owner, &agent)?;
        let reclaimed = vault.balance;

        let key = DataKey::Vault(owner.clone(), agent.clone());
        env.storage().persistent().remove(&key);
        Self::extend_instance_ttl(&env);

        if reclaimed > 0 {
            let client = token::TokenClient::new(&env, &vault.token);
            client.transfer(&env.current_contract_address(), &owner, &reclaimed);
        }

        VaultClosed {
            agent,
            owner,
            reclaimed_amount: reclaimed,
        }
        .publish(&env);

        Ok(reclaimed)
    }

    /// Executes an agent-signed HTTP-402 invoice payment through the on-chain firewall.
    ///
    /// On policy denial, no tokens move and no vault state changes, while a structured
    /// `PolicyBlocked` event is committed immutably to the Soroban ledger.
    pub fn pay_invoice(
        env: Env,
        owner: Address,
        agent: Address,
        recipient: Address,
        amount: i128,
        invoice_hash: BytesN<32>,
    ) -> Result<PaymentOutcome, Error> {
        agent.require_auth();
        if amount <= 0 {
            return Err(Error::InvalidAmount);
        }

        let mut vault = Self::load_vault_mut(&env, &owner, &agent)?;
        Self::extend_instance_ttl(&env);

        let current_day = env.ledger().sequence() / DAY_LEDGERS;
        let effective_spent = if current_day > vault.day_index {
            0
        } else {
            vault.daily_spent
        };

        if let Some(reason) = Self::check_policy(
            &env,
            &vault,
            &recipient,
            amount,
            effective_spent,
            &invoice_hash,
        )? {
            PolicyBlocked {
                agent,
                recipient,
                invoice_hash,
                owner,
                amount,
                reason,
            }
            .publish(&env);
            return Ok(PaymentOutcome::Blocked(reason));
        }

        let new_daily_spent = effective_spent.checked_add(amount).ok_or(Error::Overflow)?;
        let new_balance = vault.balance.checked_sub(amount).ok_or(Error::Overflow)?;

        // Checks-Effects-Interactions: persist state & invoice mark before external token call.
        vault.day_index = current_day;
        vault.daily_spent = new_daily_spent;
        vault.balance = new_balance;
        Self::save_vault(&env, &vault);

        let inv_key = DataKey::InvoiceUsed(owner.clone(), agent.clone(), invoice_hash.clone());
        env.storage().persistent().set(&inv_key, &true);
        env.storage()
            .persistent()
            .extend_ttl(&inv_key, TTL_THRESHOLD, TTL_BUMP);

        let client = token::TokenClient::new(&env, &vault.token);
        client.transfer(&env.current_contract_address(), &recipient, &amount);

        PaymentExecuted {
            agent,
            recipient,
            invoice_hash,
            owner,
            amount,
            daily_spent: new_daily_spent,
            remaining_balance: new_balance,
        }
        .publish(&env);

        Ok(PaymentOutcome::Executed(new_balance))
    }

    /// Strict variant of `pay_invoice` that reverts the transaction with `Err(Error)` on any
    /// policy violation. Use when a caller or facilitator requires hard atomic failure semantics.
    pub fn pay_invoice_strict(
        env: Env,
        owner: Address,
        agent: Address,
        recipient: Address,
        amount: i128,
        invoice_hash: BytesN<32>,
    ) -> Result<i128, Error> {
        match Self::pay_invoice(env, owner, agent, recipient, amount, invoice_hash)? {
            PaymentOutcome::Executed(remaining) => Ok(remaining),
            PaymentOutcome::Blocked(reason) => Err(Error::from(reason)),
        }
    }

    /// Read-only query returning the full vault state and policy for `(owner, agent)`.
    pub fn get_vault(env: Env, owner: Address, agent: Address) -> Result<Vault, Error> {
        Self::load_vault_ro(&env, &owner, &agent)
    }

    /// Read-only query returning `(owner, agent)`'s effective spend in the current ledger day.
    pub fn get_daily_spent(env: Env, owner: Address, agent: Address) -> Result<i128, Error> {
        let vault = Self::load_vault_ro(&env, &owner, &agent)?;
        let current_day = env.ledger().sequence() / DAY_LEDGERS;
        if current_day > vault.day_index {
            Ok(0)
        } else {
            Ok(vault.daily_spent)
        }
    }

    /// Read-only query returning whether `invoice_hash` has already been settled for `(owner, agent)`.
    pub fn is_invoice_used(
        env: Env,
        owner: Address,
        agent: Address,
        invoice_hash: BytesN<32>,
    ) -> bool {
        env.storage()
            .persistent()
            .has(&DataKey::InvoiceUsed(owner, agent, invoice_hash))
    }

    fn validate_policy(
        env: &Env,
        max_per_tx: i128,
        daily_limit: i128,
        expiry_ledger: u32,
    ) -> Result<(), Error> {
        if max_per_tx <= 0 || daily_limit <= 0 || max_per_tx > daily_limit {
            return Err(Error::InvalidPolicy);
        }
        if expiry_ledger <= env.ledger().sequence() {
            return Err(Error::InvalidPolicy);
        }
        Ok(())
    }

    fn check_policy(
        env: &Env,
        vault: &Vault,
        recipient: &Address,
        amount: i128,
        effective_spent: i128,
        invoice_hash: &BytesN<32>,
    ) -> Result<Option<PolicyViolation>, Error> {
        if vault.frozen {
            return Ok(Some(PolicyViolation::VaultFrozen));
        }
        if env.ledger().sequence() >= vault.expiry_ledger {
            return Ok(Some(PolicyViolation::VaultExpired));
        }
        if !vault.allowed_recipients.contains(recipient) {
            return Ok(Some(PolicyViolation::RecipientNotAllowed));
        }
        let inv_key = DataKey::InvoiceUsed(
            vault.owner.clone(),
            vault.agent.clone(),
            invoice_hash.clone(),
        );
        if env.storage().persistent().has(&inv_key) {
            return Ok(Some(PolicyViolation::InvoiceReplay));
        }
        if amount > vault.max_per_tx {
            return Ok(Some(PolicyViolation::ExceedsPerTxLimit));
        }
        let projected = effective_spent.checked_add(amount).ok_or(Error::Overflow)?;
        if projected > vault.daily_limit {
            return Ok(Some(PolicyViolation::ExceedsDailyLimit));
        }
        if amount > vault.balance {
            return Ok(Some(PolicyViolation::InsufficientBalance));
        }
        Ok(None)
    }

    fn load_vault_ro(env: &Env, owner: &Address, agent: &Address) -> Result<Vault, Error> {
        let key = DataKey::Vault(owner.clone(), agent.clone());
        env.storage()
            .persistent()
            .get(&key)
            .ok_or(Error::VaultNotFound)
    }

    fn load_vault_mut(env: &Env, owner: &Address, agent: &Address) -> Result<Vault, Error> {
        let key = DataKey::Vault(owner.clone(), agent.clone());
        let vault: Vault = env
            .storage()
            .persistent()
            .get(&key)
            .ok_or(Error::VaultNotFound)?;
        env.storage()
            .persistent()
            .extend_ttl(&key, TTL_THRESHOLD, TTL_BUMP);
        Ok(vault)
    }

    fn save_vault(env: &Env, vault: &Vault) {
        let key = DataKey::Vault(vault.owner.clone(), vault.agent.clone());
        env.storage().persistent().set(&key, vault);
        env.storage()
            .persistent()
            .extend_ttl(&key, TTL_THRESHOLD, TTL_BUMP);
    }

    fn extend_instance_ttl(env: &Env) {
        env.storage().instance().extend_ttl(TTL_THRESHOLD, TTL_BUMP);
    }
}

#[cfg(test)]
mod test;
