#![cfg(test)]

extern crate std;

use super::*;
use soroban_sdk::{
    testutils::{Address as _, Events as _, Ledger as _, MockAuth, MockAuthInvoke},
    token, vec, IntoVal,
};

mod invariants;

const STROOPS: i128 = 10_000_000; // 7-decimal Stellar standard (1.0000000 USDC/XLM)

struct Fixture {
    env: Env,
    owner: Address,
    agent: Address,
    merchant: Address,
    rogue: Address,
    token_id: Address,
    contract_id: Address,
}

impl Fixture {
    fn contract(&self) -> OrbitFirewallClient<'_> {
        OrbitFirewallClient::new(&self.env, &self.contract_id)
    }

    fn token(&self) -> token::TokenClient<'_> {
        token::TokenClient::new(&self.env, &self.token_id)
    }

    fn asset_admin(&self) -> token::StellarAssetClient<'_> {
        token::StellarAssetClient::new(&self.env, &self.token_id)
    }

    fn contract_event_count(&self) -> usize {
        self.env
            .events()
            .all()
            .filter_by_contract(&self.contract_id)
            .events()
            .len()
    }
}

fn setup() -> Fixture {
    let env = Env::default();
    env.mock_all_auths();
    env.ledger().with_mut(|li| {
        li.sequence_number = 1_000;
        li.timestamp = 1_766_654_000;
    });

    let admin = Address::generate(&env);
    let owner = Address::generate(&env);
    let agent = Address::generate(&env);
    let merchant = Address::generate(&env);
    let rogue = Address::generate(&env);

    let sac = env.register_stellar_asset_contract_v2(admin);
    let token_id = sac.address();
    let asset_admin = token::StellarAssetClient::new(&env, &token_id);
    asset_admin.mint(&owner, &(500 * STROOPS));

    // Exercise the same client, asset and assertions against a release artifact on demand.
    let contract_id = match std::env::var_os("ORBIT402_TEST_WASM") {
        Some(path) => {
            let wasm = std::fs::read(path).expect("cannot read ORBIT402_TEST_WASM");
            env.register(wasm.as_slice(), ())
        }
        None => env.register(OrbitFirewall, ()),
    };
    let contract = OrbitFirewallClient::new(&env, &contract_id);

    let allowlist = vec![&env, merchant.clone()];
    contract.create_vault(
        &owner,
        &agent,
        &token_id,
        &(200 * STROOPS),
        &(25 * STROOPS), // max_per_tx = 25
        &(50 * STROOPS), // daily_limit = 50
        &allowlist,
        &(1_000 + DAY_LEDGERS * 3), // expires in ~3 days
    );

    Fixture {
        env,
        owner,
        agent,
        merchant,
        rogue,
        token_id,
        contract_id,
    }
}

fn inv(env: &Env, byte: u8) -> BytesN<32> {
    let mut raw = [0u8; 32];
    raw[31] = byte;
    BytesN::from_array(env, &raw)
}

#[test]
fn test_happy_path_payment_and_event() {
    let f = setup();

    let outcome = f.contract().pay_invoice(
        &f.owner,
        &f.agent,
        &f.merchant,
        &(20 * STROOPS),
        &inv(&f.env, 1),
    );
    // In soroban-sdk 30.x, env.events().all() captures events from the latest invocation.
    assert_eq!(f.contract_event_count(), 1);

    assert_eq!(outcome, PaymentOutcome::Executed(180 * STROOPS));
    assert_eq!(f.token().balance(&f.merchant), 20 * STROOPS);
    assert_eq!(f.token().balance(&f.contract_id), 180 * STROOPS);
    assert_eq!(
        f.contract().get_daily_spent(&f.owner, &f.agent),
        20 * STROOPS
    );
    assert!(f
        .contract()
        .is_invoice_used(&f.owner, &f.agent, &inv(&f.env, 1)));
}

#[test]
fn test_blocks_over_per_tx_limit_without_moving_funds() {
    let f = setup();
    let hash = inv(&f.env, 2);

    let outcome = f
        .contract()
        .pay_invoice(&f.owner, &f.agent, &f.merchant, &(26 * STROOPS), &hash);
    // PolicyBlocked event IS committed on our contract because pay_invoice returns Ok(Blocked(_)).
    assert_eq!(f.contract_event_count(), 1);

    assert_eq!(
        outcome,
        PaymentOutcome::Blocked(PolicyViolation::ExceedsPerTxLimit)
    );
    assert_eq!(f.token().balance(&f.merchant), 0);
    assert_eq!(
        f.contract().get_vault(&f.owner, &f.agent).balance,
        200 * STROOPS
    );
    assert_eq!(f.contract().get_daily_spent(&f.owner, &f.agent), 0);
    // Denied invoice hashes are not consumed, so an owner-adjusted retry remains possible.
    assert!(!f.contract().is_invoice_used(&f.owner, &f.agent, &hash));
}

#[test]
fn test_daily_cap_and_ledger_day_rollover() {
    let f = setup();

    // Two valid payments hit the 50 daily_limit exactly.
    assert_eq!(
        f.contract().pay_invoice(
            &f.owner,
            &f.agent,
            &f.merchant,
            &(25 * STROOPS),
            &inv(&f.env, 10)
        ),
        PaymentOutcome::Executed(175 * STROOPS)
    );
    assert_eq!(
        f.contract().pay_invoice(
            &f.owner,
            &f.agent,
            &f.merchant,
            &(25 * STROOPS),
            &inv(&f.env, 11)
        ),
        PaymentOutcome::Executed(150 * STROOPS)
    );

    // Third payment on the same ledger day must be blocked.
    assert_eq!(
        f.contract().pay_invoice(
            &f.owner,
            &f.agent,
            &f.merchant,
            &(1 * STROOPS),
            &inv(&f.env, 12)
        ),
        PaymentOutcome::Blocked(PolicyViolation::ExceedsDailyLimit)
    );
    assert_eq!(f.token().balance(&f.merchant), 50 * STROOPS);

    // Advance ledger sequence into the next fixed day window (+DAY_LEDGERS).
    f.env.ledger().with_mut(|li| {
        li.sequence_number += DAY_LEDGERS;
        li.timestamp += 86_400;
    });

    assert_eq!(f.contract().get_daily_spent(&f.owner, &f.agent), 0);
    assert_eq!(
        f.contract().pay_invoice(
            &f.owner,
            &f.agent,
            &f.merchant,
            &(15 * STROOPS),
            &inv(&f.env, 12)
        ),
        PaymentOutcome::Executed(135 * STROOPS)
    );
    assert_eq!(f.token().balance(&f.merchant), 65 * STROOPS);
}

#[test]
fn test_blocks_unauthorized_recipient_and_allows_owner_update() {
    let f = setup();

    let blocked = f.contract().pay_invoice(
        &f.owner,
        &f.agent,
        &f.rogue,
        &(5 * STROOPS),
        &inv(&f.env, 20),
    );
    assert_eq!(
        blocked,
        PaymentOutcome::Blocked(PolicyViolation::RecipientNotAllowed)
    );
    assert_eq!(f.token().balance(&f.rogue), 0);

    f.contract().add_recipient(&f.owner, &f.agent, &f.rogue);
    assert_eq!(f.contract_event_count(), 1);

    let allowed = f.contract().pay_invoice(
        &f.owner,
        &f.agent,
        &f.rogue,
        &(5 * STROOPS),
        &inv(&f.env, 20),
    );
    assert_eq!(allowed, PaymentOutcome::Executed(195 * STROOPS));
    assert_eq!(f.token().balance(&f.rogue), 5 * STROOPS);

    assert!(f.contract().remove_recipient(&f.owner, &f.agent, &f.rogue));
    assert_eq!(f.contract_event_count(), 1);

    let blocked_again = f.contract().pay_invoice(
        &f.owner,
        &f.agent,
        &f.rogue,
        &(5 * STROOPS),
        &inv(&f.env, 21),
    );
    assert_eq!(
        blocked_again,
        PaymentOutcome::Blocked(PolicyViolation::RecipientNotAllowed)
    );
}

#[test]
fn test_blocks_invoice_replay() {
    let f = setup();
    let hash = inv(&f.env, 42);

    assert_eq!(
        f.contract()
            .pay_invoice(&f.owner, &f.agent, &f.merchant, &(10 * STROOPS), &hash),
        PaymentOutcome::Executed(190 * STROOPS)
    );
    assert_eq!(
        f.contract()
            .pay_invoice(&f.owner, &f.agent, &f.merchant, &(10 * STROOPS), &hash),
        PaymentOutcome::Blocked(PolicyViolation::InvoiceReplay)
    );
    assert_eq!(f.token().balance(&f.merchant), 10 * STROOPS);
}

#[test]
fn test_blocks_expired_vault_while_owner_can_reclaim() {
    let f = setup();

    f.env.ledger().with_mut(|li| {
        li.sequence_number = 1_000 + DAY_LEDGERS * 3;
    });

    assert_eq!(
        f.contract().pay_invoice(
            &f.owner,
            &f.agent,
            &f.merchant,
            &(5 * STROOPS),
            &inv(&f.env, 50)
        ),
        PaymentOutcome::Blocked(PolicyViolation::VaultExpired)
    );

    // Owner always retains unconditional withdrawal rights after expiry.
    let remaining = f.contract().withdraw(&f.owner, &f.agent, &(200 * STROOPS));
    assert_eq!(remaining, 0);
    assert_eq!(f.token().balance(&f.owner), 500 * STROOPS);
}

#[test]
fn test_instant_owner_freeze_unfreeze_and_withdraw() {
    let f = setup();

    f.contract().freeze(&f.owner, &f.agent);
    // Only the owner authorized freeze — never the agent (checked immediately before read-only getter).
    let auths = f.env.auths();
    assert_eq!(auths.len(), 1);
    assert_eq!(auths[0].0, f.owner);
    assert!(f.contract().get_vault(&f.owner, &f.agent).frozen);

    assert_eq!(
        f.contract().pay_invoice(
            &f.owner,
            &f.agent,
            &f.merchant,
            &(5 * STROOPS),
            &inv(&f.env, 60)
        ),
        PaymentOutcome::Blocked(PolicyViolation::VaultFrozen)
    );

    // Agent auth is strictly scoped to pay_invoice.
    let pay_auths = f.env.auths();
    assert_eq!(pay_auths.len(), 1);
    assert_eq!(pay_auths[0].0, f.agent);

    // Owner can withdraw while frozen.
    assert_eq!(
        f.contract().withdraw(&f.owner, &f.agent, &(150 * STROOPS)),
        50 * STROOPS
    );
    assert_eq!(f.token().balance(&f.owner), 450 * STROOPS);

    // Owner unfreezes and remaining vault balance stays spendable under policy.
    f.contract().unfreeze(&f.owner, &f.agent);
    assert!(!f.contract().get_vault(&f.owner, &f.agent).frozen);
    assert_eq!(
        f.contract().pay_invoice(
            &f.owner,
            &f.agent,
            &f.merchant,
            &(10 * STROOPS),
            &inv(&f.env, 60)
        ),
        PaymentOutcome::Executed(40 * STROOPS)
    );
}

#[test]
fn test_pay_invoice_strict_reverts_on_violation() {
    let f = setup();
    let res = f.contract().try_pay_invoice_strict(
        &f.owner,
        &f.agent,
        &f.rogue,
        &(5 * STROOPS),
        &inv(&f.env, 77),
    );
    assert_eq!(res, Err(Ok(Error::RecipientNotAllowed)));
    assert_eq!(f.token().balance(&f.rogue), 0);
}

#[test]
fn test_policy_blocks_when_balance_insufficient() {
    let f = setup();
    f.contract().withdraw(&f.owner, &f.agent, &(195 * STROOPS));
    assert_eq!(
        f.contract().get_vault(&f.owner, &f.agent).balance,
        5 * STROOPS
    );

    assert_eq!(
        f.contract().pay_invoice(
            &f.owner,
            &f.agent,
            &f.merchant,
            &(10 * STROOPS),
            &inv(&f.env, 88)
        ),
        PaymentOutcome::Blocked(PolicyViolation::InsufficientBalance)
    );
}

#[test]
fn test_deposit_and_policy_update() {
    let f = setup();
    assert_eq!(
        f.contract().deposit(&f.owner, &f.agent, &(50 * STROOPS)),
        250 * STROOPS
    );
    assert_eq!(f.contract_event_count(), 1);

    f.contract().update_policy(
        &f.owner,
        &f.agent,
        &(40 * STROOPS),
        &(100 * STROOPS),
        &(1_000 + DAY_LEDGERS * 10),
    );
    assert_eq!(f.contract_event_count(), 1);

    let v = f.contract().get_vault(&f.owner, &f.agent);
    assert_eq!(v.max_per_tx, 40 * STROOPS);
    assert_eq!(v.daily_limit, 100 * STROOPS);
    assert_eq!(v.token, f.token_id);
    assert_eq!(
        f.contract().pay_invoice(
            &f.owner,
            &f.agent,
            &f.merchant,
            &(35 * STROOPS),
            &inv(&f.env, 99)
        ),
        PaymentOutcome::Executed(215 * STROOPS)
    );
}

#[test]
fn test_invalid_policy_rejected() {
    let f = setup();
    let agent2 = Address::generate(&f.env);
    let allowlist = vec![&f.env, f.merchant.clone()];
    let res = f.contract().try_create_vault(
        &f.owner,
        &agent2,
        &f.token_id,
        &(10 * STROOPS),
        &(60 * STROOPS), // max_per_tx > daily_limit
        &(50 * STROOPS),
        &allowlist,
        &(1_000 + DAY_LEDGERS),
    );
    assert_eq!(res, Err(Ok(Error::InvalidPolicy)));
}

#[test]
fn test_rejects_unauthorized_calls_and_wrong_signer() {
    let f = setup();
    // Clear mocked auths so Soroban enforces real authorization requirements.
    f.env.set_auths(&[]);

    assert!(f
        .contract()
        .try_withdraw(&f.owner, &f.agent, &(10 * STROOPS))
        .is_err());
    assert!(f.contract().try_freeze(&f.owner, &f.agent).is_err());
    assert!(f.contract().try_close_vault(&f.owner, &f.agent).is_err());
    assert!(f
        .contract()
        .try_pay_invoice(
            &f.owner,
            &f.agent,
            &f.merchant,
            &(5 * STROOPS),
            &inv(&f.env, 101)
        )
        .is_err());

    // Wrong signer: agent attempts to authorize owner-only freeze().
    let wrong_signer_res = f
        .contract()
        .mock_auths(&[MockAuth {
            address: &f.agent,
            invoke: &MockAuthInvoke {
                contract: &f.contract_id,
                fn_name: "freeze",
                args: (&f.owner, &f.agent).into_val(&f.env),
                sub_invokes: &[],
            },
        }])
        .try_freeze(&f.owner, &f.agent);
    assert!(wrong_signer_res.is_err());

    // Wrong signer: owner attempts to sign agent-only pay_invoice().
    let wrong_pay_res = f
        .contract()
        .mock_auths(&[MockAuth {
            address: &f.owner,
            invoke: &MockAuthInvoke {
                contract: &f.contract_id,
                fn_name: "pay_invoice",
                args: (
                    &f.owner,
                    &f.agent,
                    &f.merchant,
                    5 * STROOPS,
                    inv(&f.env, 102),
                )
                    .into_val(&f.env),
                sub_invokes: &[],
            },
        }])
        .try_pay_invoice(
            &f.owner,
            &f.agent,
            &f.merchant,
            &(5 * STROOPS),
            &inv(&f.env, 102),
        );
    assert!(wrong_pay_res.is_err());
}

#[test]
fn test_rejects_duplicate_recipients_and_self_contract_recipient() {
    let f = setup();
    let agent2 = Address::generate(&f.env);

    // Duplicate recipient in create_vault rejected.
    let dup_list = vec![&f.env, f.merchant.clone(), f.merchant.clone()];
    let res_dup = f.contract().try_create_vault(
        &f.owner,
        &agent2,
        &f.token_id,
        &(10 * STROOPS),
        &(5 * STROOPS),
        &(10 * STROOPS),
        &dup_list,
        &(1_000 + DAY_LEDGERS),
    );
    assert_eq!(res_dup, Err(Ok(Error::InvalidPolicy)));

    // Contract address itself as recipient rejected in create_vault and add_recipient.
    let self_list = vec![&f.env, f.contract_id.clone()];
    let res_self = f.contract().try_create_vault(
        &f.owner,
        &agent2,
        &f.token_id,
        &(10 * STROOPS),
        &(5 * STROOPS),
        &(10 * STROOPS),
        &self_list,
        &(1_000 + DAY_LEDGERS),
    );
    assert_eq!(res_self, Err(Ok(Error::InvalidPolicy)));

    let res_add_self = f
        .contract()
        .try_add_recipient(&f.owner, &f.agent, &f.contract_id);
    assert_eq!(res_add_self, Err(Ok(Error::InvalidPolicy)));
}

#[test]
fn test_rejects_owner_equals_agent_duplicate_vault_and_missing_vault() {
    let f = setup();
    let allowlist = vec![&f.env, f.merchant.clone()];

    // owner == agent rejected.
    let res_same = f.contract().try_create_vault(
        &f.owner,
        &f.owner,
        &f.token_id,
        &(10 * STROOPS),
        &(5 * STROOPS),
        &(10 * STROOPS),
        &allowlist,
        &(1_000 + DAY_LEDGERS),
    );
    assert_eq!(res_same, Err(Ok(Error::InvalidPolicy)));

    // Duplicate (owner, agent) vault rejected.
    let res_exists = f.contract().try_create_vault(
        &f.owner,
        &f.agent,
        &f.token_id,
        &(10 * STROOPS),
        &(5 * STROOPS),
        &(10 * STROOPS),
        &allowlist,
        &(1_000 + DAY_LEDGERS),
    );
    assert_eq!(res_exists, Err(Ok(Error::VaultAlreadyExists)));

    // Missing vault returns VaultNotFound.
    let missing_agent = Address::generate(&f.env);
    assert_eq!(
        f.contract().try_get_vault(&f.owner, &missing_agent),
        Err(Ok(Error::VaultNotFound))
    );
}

#[test]
fn test_allowlist_max_len_enforced() {
    let f = setup();
    // Vault already has 1 allowlisted recipient (`merchant`); add 31 more to hit 32.
    for _ in 0..(MAX_ALLOWLIST_LEN - 1) {
        let vendor = Address::generate(&f.env);
        f.contract().add_recipient(&f.owner, &f.agent, &vendor);
    }
    assert_eq!(
        f.contract()
            .get_vault(&f.owner, &f.agent)
            .allowed_recipients
            .len(),
        MAX_ALLOWLIST_LEN
    );

    // 33rd recipient must fail with AllowlistFull.
    let extra = Address::generate(&f.env);
    assert_eq!(
        f.contract().try_add_recipient(&f.owner, &f.agent, &extra),
        Err(Ok(Error::AllowlistFull))
    );
}

#[test]
fn test_multi_agent_vault_isolation_and_solvency_invariant() {
    let f = setup();
    let agent2 = Address::generate(&f.env);
    let allowlist = vec![&f.env, f.merchant.clone()];

    f.contract().create_vault(
        &f.owner,
        &agent2,
        &f.token_id,
        &(100 * STROOPS),
        &(100 * STROOPS),
        &(200 * STROOPS), // daily_limit > balance so InsufficientBalance triggers after 90 spent
        &allowlist,
        &(1_000 + DAY_LEDGERS * 3),
    );

    // Agent 2 spends 90, leaving 10; attempting to spend 20 must fail with InsufficientBalance
    // even though the contract holds 210 tokens total (200 belonging to Agent 1).
    assert_eq!(
        f.contract().pay_invoice(
            &f.owner,
            &agent2,
            &f.merchant,
            &(90 * STROOPS),
            &inv(&f.env, 120)
        ),
        PaymentOutcome::Executed(10 * STROOPS)
    );
    assert_eq!(
        f.contract().pay_invoice(
            &f.owner,
            &agent2,
            &f.merchant,
            &(20 * STROOPS),
            &inv(&f.env, 121)
        ),
        PaymentOutcome::Blocked(PolicyViolation::InsufficientBalance)
    );

    // Solvency invariant: sum of per-vault balances == contract's actual token balance.
    let v1 = f.contract().get_vault(&f.owner, &f.agent);
    let v2 = f.contract().get_vault(&f.owner, &agent2);
    assert_eq!(v1.balance + v2.balance, f.token().balance(&f.contract_id));
}

#[test]
fn test_cross_agent_invoice_hash_no_griefing() {
    let f = setup();
    let agent2 = Address::generate(&f.env);
    let allowlist = vec![&f.env, f.merchant.clone()];
    f.contract().create_vault(
        &f.owner,
        &agent2,
        &f.token_id,
        &(100 * STROOPS),
        &(25 * STROOPS),
        &(50 * STROOPS),
        &allowlist,
        &(1_000 + DAY_LEDGERS * 3),
    );

    let shared_hash = inv(&f.env, 200);
    assert_eq!(
        f.contract().pay_invoice(
            &f.owner,
            &f.agent,
            &f.merchant,
            &(10 * STROOPS),
            &shared_hash
        ),
        PaymentOutcome::Executed(190 * STROOPS)
    );
    // Agent 1 cannot replay shared_hash.
    assert_eq!(
        f.contract().pay_invoice(
            &f.owner,
            &f.agent,
            &f.merchant,
            &(10 * STROOPS),
            &shared_hash
        ),
        PaymentOutcome::Blocked(PolicyViolation::InvoiceReplay)
    );
    // Agent 2 is completely unaffected by Agent 1's invoice hash (no cross-agent griefing).
    assert_eq!(
        f.contract().pay_invoice(
            &f.owner,
            &agent2,
            &f.merchant,
            &(10 * STROOPS),
            &shared_hash
        ),
        PaymentOutcome::Executed(90 * STROOPS)
    );
}

#[test]
fn test_no_vault_squatting_by_different_owner() {
    let f = setup();
    let attacker = Address::generate(&f.env);
    let fresh_agent = Address::generate(&f.env);
    let allowlist = vec![&f.env, f.merchant.clone()];

    // Attacker tries to squat `fresh_agent` with 0 deposit before legitimate owner arrives.
    f.contract().create_vault(
        &attacker,
        &fresh_agent,
        &f.token_id,
        &0,
        &(1 * STROOPS),
        &(1 * STROOPS),
        &allowlist,
        &(1_000 + DAY_LEDGERS),
    );

    // Legitimate owner creates `(owner, fresh_agent)` without collision and funds it normally.
    f.contract().create_vault(
        &f.owner,
        &fresh_agent,
        &f.token_id,
        &(50 * STROOPS),
        &(25 * STROOPS),
        &(50 * STROOPS),
        &allowlist,
        &(1_000 + DAY_LEDGERS * 2),
    );
    assert_eq!(
        f.contract().pay_invoice(
            &f.owner,
            &fresh_agent,
            &f.merchant,
            &(10 * STROOPS),
            &inv(&f.env, 210)
        ),
        PaymentOutcome::Executed(40 * STROOPS)
    );
}

#[test]
fn test_close_vault_reclaims_funds_and_preserves_replay_lock() {
    let f = setup();
    let hash = inv(&f.env, 222);

    assert_eq!(
        f.contract()
            .pay_invoice(&f.owner, &f.agent, &f.merchant, &(15 * STROOPS), &hash),
        PaymentOutcome::Executed(185 * STROOPS)
    );

    let owner_before = f.token().balance(&f.owner);
    let reclaimed = f.contract().close_vault(&f.owner, &f.agent);
    assert_eq!(reclaimed, 185 * STROOPS);
    assert_eq!(f.token().balance(&f.owner), owner_before + 185 * STROOPS);
    assert_eq!(f.token().balance(&f.contract_id), 0);
    assert_eq!(
        f.contract().try_get_vault(&f.owner, &f.agent),
        Err(Ok(Error::VaultNotFound))
    );

    // Recreate vault for the same (owner, agent); old invoice hash remains permanently blocked.
    f.asset_admin().mint(&f.owner, &(50 * STROOPS));
    let allowlist = vec![&f.env, f.merchant.clone()];
    f.contract().create_vault(
        &f.owner,
        &f.agent,
        &f.token_id,
        &(50 * STROOPS),
        &(25 * STROOPS),
        &(50 * STROOPS),
        &allowlist,
        &(1_000 + DAY_LEDGERS * 3),
    );
    assert_eq!(
        f.contract()
            .pay_invoice(&f.owner, &f.agent, &f.merchant, &(15 * STROOPS), &hash),
        PaymentOutcome::Blocked(PolicyViolation::InvoiceReplay)
    );
}
