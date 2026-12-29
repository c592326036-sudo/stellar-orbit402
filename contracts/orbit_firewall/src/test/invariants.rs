//! Boundary and accounting checks shared by the native and Wasm fixtures.
use super::*;
use soroban_sdk::{
    events::Event,
    testutils::{
        storage::{Instance as _, Persistent as _},
        IssuerFlags,
    },
};

impl Fixture {
    fn vault(&self) -> Vault {
        self.contract().get_vault(&self.owner, &self.agent)
    }

    fn balances(&self) -> [i128; 3] {
        let token = self.token();
        [
            token.balance(&self.owner),
            token.balance(&self.contract_id),
            token.balance(&self.merchant),
        ]
    }

    fn assert_event(&self, event: impl Event) {
        assert_eq!(
            self.env
                .events()
                .all()
                .filter_by_contract(&self.contract_id),
            [event.to_xdr(&self.env, &self.contract_id)]
        );
    }

    // Inspect events before getters, which start a new SDK invocation.
    fn assert_denial(
        &self,
        amount: i128,
        hash: &BytesN<32>,
        reason: PolicyViolation,
        error: Error,
    ) {
        let c = self.contract();
        let snapshot = || {
            (
                self.vault(),
                self.balances(),
                c.is_invoice_used(&self.owner, &self.agent, hash),
            )
        };
        let before = snapshot();
        assert_eq!(
            c.pay_invoice(&self.owner, &self.agent, &self.merchant, &amount, hash),
            PaymentOutcome::Blocked(reason)
        );
        self.assert_event(PolicyBlocked {
            agent: self.agent.clone(),
            recipient: self.merchant.clone(),
            invoice_hash: hash.clone(),
            owner: self.owner.clone(),
            amount,
            reason,
        });
        assert_eq!(snapshot(), before);
        assert_eq!(
            c.try_pay_invoice_strict(&self.owner, &self.agent, &self.merchant, &amount, hash),
            Err(Ok(error))
        );
        assert!(self.env.events().all().events().is_empty());
        assert_eq!(snapshot(), before);
    }

    fn ttls(&self, hash: &BytesN<32>) -> (u32, u32, u32) {
        self.env.as_contract(&self.contract_id, || {
            let storage = self.env.storage();
            let vault = DataKey::Vault(self.owner.clone(), self.agent.clone());
            let invoice =
                DataKey::InvoiceUsed(self.owner.clone(), self.agent.clone(), hash.clone());
            (
                storage.instance().get_ttl(),
                storage.persistent().get_ttl(&vault),
                storage.persistent().get_ttl(&invoice),
            )
        })
    }
}

#[test]
fn both_entrypoints_use_the_same_first_match_and_preserve_denied_state() {
    use PolicyViolation::*;
    let f = setup();
    let c = f.contract();
    let (owner, agent, vendor) = (&f.owner, &f.agent, &f.merchant);
    let used = inv(&f.env, 1);
    let fresh = inv(&f.env, 2);
    let expiry = f.env.ledger().sequence() + 1;

    // Start with all seven gates closed, then clear one condition at a time.
    c.update_policy(owner, agent, &1, &1, &expiry);
    let remaining = c.pay_invoice_strict(owner, agent, vendor, &1, &used);
    assert_eq!(c.withdraw(owner, agent, &remaining), 0);
    assert!(c.remove_recipient(owner, agent, vendor));
    c.freeze(owner, agent);
    f.env.ledger().set_sequence_number(expiry);
    f.assert_denial(2, &used, VaultFrozen, Error::VaultFrozen);
    c.unfreeze(owner, agent);
    f.assert_denial(2, &used, VaultExpired, Error::VaultExpired);
    c.update_policy(owner, agent, &1, &1, &(expiry + 1));
    f.assert_denial(2, &used, RecipientNotAllowed, Error::RecipientNotAllowed);
    c.add_recipient(owner, agent, vendor);
    f.assert_denial(2, &used, InvoiceReplay, Error::InvoiceReplay);
    f.assert_denial(2, &fresh, ExceedsPerTxLimit, Error::ExceedsPerTxLimit);
    f.assert_denial(1, &fresh, ExceedsDailyLimit, Error::ExceedsDailyLimit);
    c.update_policy(owner, agent, &1, &2, &(expiry + 1));
    f.assert_denial(1, &fresh, InsufficientBalance, Error::InsufficientBalance);
    assert_eq!(c.deposit(owner, agent, &1), 1);
    assert_eq!(c.pay_invoice_strict(owner, agent, vendor, &1, &fresh), 0);
    assert_eq!(f.balances(), [500 * STROOPS - 2, 0, 2]);
    assert_eq!(f.vault().daily_spent, 2);
}

#[test]
fn nonpositive_flows_are_input_errors_even_at_i128_min() {
    let f = setup();
    let c = f.contract();
    let (o, a, m) = (&f.owner, &f.agent, &f.merchant);
    let before = (f.vault(), f.balances());
    let hash = inv(&f.env, 0);
    for amount in [i128::MIN, -1, 0] {
        assert_eq!(c.try_deposit(o, a, &amount), Err(Ok(Error::InvalidAmount)));
        assert_eq!(c.try_withdraw(o, a, &amount), Err(Ok(Error::InvalidAmount)));
        assert_eq!(
            c.try_pay_invoice(o, a, m, &amount, &hash),
            Err(Ok(Error::InvalidAmount))
        );
        assert_eq!(
            c.try_pay_invoice_strict(o, a, m, &amount, &hash),
            Err(Ok(Error::InvalidAmount))
        );
        assert_eq!((f.vault(), f.balances()), before);
        assert!(!c.is_invoice_used(o, a, &hash));
    }
    assert_eq!(
        c.try_withdraw(o, a, &(before.0.balance + 1)),
        Err(Ok(Error::InsufficientBalance))
    );
    assert_eq!((f.vault(), f.balances()), before);
}

#[test]
fn checked_add_overflow_is_a_hard_error_without_wrapping_or_consuming_a_lock() {
    let f = setup();
    let c = f.contract();
    let (o, a, m) = (&f.owner, &f.agent, &f.merchant);
    c.update_policy(o, a, &i128::MAX, &i128::MAX, &u32::MAX);
    c.pay_invoice_strict(o, a, m, &1, &inv(&f.env, 1));
    let before = (f.vault(), f.balances());
    let hash = inv(&f.env, 2);
    assert_eq!(c.try_deposit(o, a, &i128::MAX), Err(Ok(Error::Overflow)));
    assert_eq!(
        c.try_pay_invoice(o, a, m, &i128::MAX, &hash),
        Err(Ok(Error::Overflow))
    );
    assert!(f.env.events().all().events().is_empty());
    assert_eq!(
        c.try_pay_invoice_strict(o, a, m, &i128::MAX, &hash),
        Err(Ok(Error::Overflow))
    );
    assert!(!c.is_invoice_used(o, a, &hash));
    assert_eq!((f.vault(), f.balances()), before);
}

#[test]
fn invalid_policy_changes_leave_the_previous_terms_intact() {
    let f = setup();
    let c = f.contract();
    let before = f.vault();
    let now = f.env.ledger().sequence();
    for (per_tx, day, expiry) in [
        (0, 1, now + 1),
        (-1, 1, now + 1),
        (1, 0, now + 1),
        (2, 1, now + 1),
        (1, 1, now),
        (1, 1, now - 1),
    ] {
        assert_eq!(
            c.try_update_policy(&f.owner, &f.agent, &per_tx, &day, &expiry),
            Err(Ok(Error::InvalidPolicy))
        );
        assert_eq!(f.vault(), before);
    }
}

#[test]
fn tightening_a_cap_keeps_spend_until_the_exact_fixed_window_boundary() {
    let f = setup();
    let c = f.contract();
    let (o, a, m) = (&f.owner, &f.agent, &f.merchant);
    f.env.ledger().set_sequence_number(DAY_LEDGERS - 1);
    c.pay_invoice_strict(o, a, m, &3, &inv(&f.env, 1));
    c.update_policy(o, a, &2, &2, &(DAY_LEDGERS + 1));
    assert_eq!(c.get_daily_spent(o, a), 3);
    let retry = inv(&f.env, 2);
    f.assert_denial(
        2,
        &retry,
        PolicyViolation::ExceedsDailyLimit,
        Error::ExceedsDailyLimit,
    );
    let previous = f.vault();
    f.env.ledger().set_sequence_number(DAY_LEDGERS);
    assert_eq!(c.get_daily_spent(o, a), 0);
    assert_eq!(f.vault(), previous);
    f.assert_denial(
        3,
        &retry,
        PolicyViolation::ExceedsPerTxLimit,
        Error::ExceedsPerTxLimit,
    );
    assert_eq!(
        c.pay_invoice_strict(o, a, m, &2, &retry),
        previous.balance - 2
    );
    let current = f.vault();
    assert_eq!((current.day_index, current.daily_spent), (1, 2));
    assert_eq!(f.token().balance(m), 5);
}

#[test]
fn deposit_and_strict_payment_accept_exact_owner_and_agent_invocations() {
    let f = setup();
    let c = f.contract();
    let (o, a, m) = (&f.owner, &f.agent, &f.merchant);
    let hash = inv(&f.env, 7);
    f.env.set_auths(&[]);
    let deposit = c
        .mock_auths(&[MockAuth {
            address: o,
            invoke: &MockAuthInvoke {
                contract: &f.contract_id,
                fn_name: "deposit",
                args: (o, a, 1_i128).into_val(&f.env),
                sub_invokes: &[MockAuthInvoke {
                    contract: &f.token_id,
                    fn_name: "transfer",
                    args: (o, &f.contract_id, 1_i128).into_val(&f.env),
                    sub_invokes: &[],
                }],
            },
        }])
        .deposit(o, a, &1);
    assert_eq!(deposit, 200 * STROOPS + 1);
    let remaining = c
        .mock_auths(&[MockAuth {
            address: a,
            invoke: &MockAuthInvoke {
                contract: &f.contract_id,
                fn_name: "pay_invoice_strict",
                args: (o, a, m, 1_i128, &hash).into_val(&f.env),
                sub_invokes: &[],
            },
        }])
        .pay_invoice_strict(o, a, m, &1, &hash);
    assert_eq!(remaining, 200 * STROOPS);
    f.assert_event(PaymentExecuted {
        agent: a.clone(),
        recipient: m.clone(),
        invoice_hash: hash.clone(),
        owner: o.clone(),
        amount: 1,
        daily_spent: 1,
        remaining_balance: remaining,
    });
    assert_eq!(f.balances(), [300 * STROOPS - 1, 200 * STROOPS, 1]);
    assert!(c.is_invoice_used(o, a, &hash));
}

#[test]
fn failed_funding_rolls_back_both_creation_and_top_up() {
    let f = setup();
    let c = f.contract();
    let other = Address::generate(&f.env);
    let before = (f.vault(), f.balances());
    let short = before.1[0] + 1;
    assert!(c
        .try_create_vault(
            &f.owner,
            &other,
            &f.token_id,
            &short,
            &1,
            &1,
            &vec![&f.env],
            &DAY_LEDGERS
        )
        .is_err());
    assert!(f.env.events().all().events().is_empty());
    assert_eq!(
        c.try_get_vault(&f.owner, &other),
        Err(Ok(Error::VaultNotFound))
    );
    assert!(c.try_deposit(&f.owner, &f.agent, &short).is_err());
    assert!(f.env.events().all().events().is_empty());
    assert_eq!((f.vault(), f.balances()), before);
    assert_eq!(c.deposit(&f.owner, &f.agent, &(short - 1)), 500 * STROOPS);
    assert_eq!(f.balances(), [0, 500 * STROOPS, 0]);
}

#[test]
fn sac_transfer_failure_restores_invoice_withdrawal_and_close_state() {
    let f = setup();
    let c = f.contract();
    let (o, m) = (&f.owner, &f.merchant);
    let a = Address::generate(&f.env);
    let sac = f
        .env
        .register_stellar_asset_contract_v2(Address::generate(&f.env));
    sac.issuer().set_flag(IssuerFlags::RevocableFlag);
    let id = sac.address();
    let admin = token::StellarAssetClient::new(&f.env, &id);
    let token = token::TokenClient::new(&f.env, &id);
    admin.mint(o, &9);
    c.create_vault(
        o,
        &a,
        &id,
        &9,
        &5,
        &9,
        &vec![&f.env, m.clone()],
        &DAY_LEDGERS,
    );
    let initial = c.get_vault(o, &a);
    let hash = inv(&f.env, 42);
    // A standard SAC may decline to credit a recipient. No partial effects may commit.
    admin.set_authorized(m, &false);
    assert!(c.try_pay_invoice(o, &a, m, &5, &hash).is_err());
    assert!(f.env.events().all().events().is_empty());
    assert_eq!(c.get_vault(o, &a), initial);
    assert!(!c.is_invoice_used(o, &a, &hash));
    assert_eq!(token.balance(&f.contract_id), 9);
    assert_eq!(token.balance(m), 0);
    admin.set_authorized(m, &true);
    assert_eq!(c.pay_invoice_strict(o, &a, m, &5, &hash), 4);
    let settled = c.get_vault(o, &a);
    admin.set_authorized(o, &false);
    assert!(c.try_withdraw(o, &a, &1).is_err());
    assert_eq!(c.get_vault(o, &a), settled);
    assert!(c.try_close_vault(o, &a).is_err());
    assert_eq!(c.get_vault(o, &a), settled);
    assert_eq!(token.balance(&f.contract_id), 4);
    admin.set_authorized(o, &true);
    assert_eq!(c.close_vault(o, &a), 4);
    assert_eq!(
        [
            token.balance(o),
            token.balance(&f.contract_id),
            token.balance(m)
        ],
        [4, 0, 5]
    );
    assert_eq!(f.balances(), [300 * STROOPS, 200 * STROOPS, 0]);
}

#[test]
fn same_agent_and_hash_settle_independently_for_two_owners() {
    let f = setup();
    let c = f.contract();
    let other = Address::generate(&f.env);
    let (a, m) = (&f.agent, &f.merchant);
    let hash = inv(&f.env, 9);
    f.asset_admin().mint(&other, &7);
    c.create_vault(
        &other,
        a,
        &f.token_id,
        &7,
        &7,
        &7,
        &vec![&f.env, m.clone()],
        &DAY_LEDGERS,
    );
    c.pay_invoice_strict(&f.owner, a, m, &1, &hash);
    assert!(!c.is_invoice_used(&other, a, &hash));
    assert_eq!(c.pay_invoice_strict(&other, a, m, &7, &hash), 0);
    assert_eq!(c.close_vault(&other, a), 0);
    f.assert_event(VaultClosed {
        owner: other.clone(),
        agent: a.clone(),
        reclaimed_amount: 0,
    });
    assert!(c.is_invoice_used(&other, a, &hash));
    assert!(c.is_invoice_used(&f.owner, a, &hash));
    assert_eq!(f.vault().daily_spent, 1);
    assert_eq!(f.vault().balance, f.token().balance(&f.contract_id));
    assert_eq!(f.balances(), [300 * STROOPS, 200 * STROOPS - 1, 8]);
}

#[test]
fn creation_checks_funding_and_capacity_before_saving_an_empty_vault() {
    let f = setup();
    let c = f.contract();
    let a = Address::generate(&f.env);
    let create = |deposit, list: &Vec<Address>| {
        c.try_create_vault(
            &f.owner,
            &a,
            &f.token_id,
            &deposit,
            &1,
            &1,
            list,
            &DAY_LEDGERS,
        )
    };
    let mut list = Vec::new(&f.env);
    assert_eq!(create(-1, &list), Err(Ok(Error::InvalidAmount)));
    for _ in 0..=MAX_ALLOWLIST_LEN {
        list.push_back(Address::generate(&f.env));
    }
    assert_eq!(create(0, &list), Err(Ok(Error::AllowlistFull)));
    assert_eq!(c.try_get_vault(&f.owner, &a), Err(Ok(Error::VaultNotFound)));
    let extra = list.pop_back().unwrap();
    assert_eq!(create(0, &list), Ok(Ok(())));
    let first = list.first().unwrap();
    c.add_recipient(&f.owner, &a, &first);
    assert_eq!(f.contract_event_count(), 0);
    assert_eq!(c.get_vault(&f.owner, &a).allowed_recipients, list);
    assert!(c.remove_recipient(&f.owner, &a, &first));
    assert!(!c.remove_recipient(&f.owner, &a, &first));
    assert_eq!(f.contract_event_count(), 0);
    c.add_recipient(&f.owner, &a, &extra);
    let final_list = c.get_vault(&f.owner, &a).allowed_recipients;
    assert_eq!(final_list.len(), MAX_ALLOWLIST_LEN);
    assert!(final_list.contains(&extra) && !final_list.contains(&first));
    assert_eq!(f.balances(), [300 * STROOPS, 200 * STROOPS, 0]);
}

#[test]
fn ttl_readers_and_strict_errors_preserve_rent_while_audit_calls_renew_only_live_state() {
    let f = setup();
    let c = f.contract();
    let (o, a, m) = (&f.owner, &f.agent, &f.merchant);
    let hash = inv(&f.env, 1);
    c.pay_invoice_strict(o, a, m, &1, &hash);
    assert_eq!(f.ttls(&hash), (TTL_BUMP, TTL_BUMP, TTL_BUMP));
    let threshold_at = f.env.ledger().sequence() + TTL_BUMP - TTL_THRESHOLD;
    f.env.ledger().set_sequence_number(threshold_at - 1);
    c.freeze(o, a);
    let above = TTL_THRESHOLD + 1;
    assert_eq!(f.ttls(&hash), (above, above, above));
    f.env.ledger().set_sequence_number(threshold_at);
    f.env.set_auths(&[]);
    let before = f.vault();
    assert_eq!(c.get_daily_spent(o, a), 0);
    assert!(c.is_invoice_used(o, a, &hash));
    let at = (TTL_THRESHOLD, TTL_THRESHOLD, TTL_THRESHOLD);
    assert_eq!(f.ttls(&hash), at);
    f.env.mock_all_auths();
    let unused = inv(&f.env, 2);
    assert_eq!(
        c.try_pay_invoice_strict(o, a, m, &1, &unused),
        Err(Ok(Error::VaultFrozen))
    );
    assert_eq!(f.ttls(&hash), at);
    assert_eq!(
        c.pay_invoice(o, a, m, &1, &unused),
        PaymentOutcome::Blocked(PolicyViolation::VaultFrozen)
    );
    assert_eq!(f.ttls(&hash), (TTL_BUMP, TTL_BUMP, TTL_THRESHOLD));
    assert_eq!(f.vault(), before);
    assert!(!c.is_invoice_used(o, a, &unused));
}

#[test]
fn idempotent_allowlist_writes_keep_instance_and_vault_ttl_in_step() {
    for duplicate_add in [true, false] {
        let f = setup();
        let c = f.contract();
        let hash = inv(&f.env, 1);
        c.pay_invoice_strict(&f.owner, &f.agent, &f.merchant, &1, &hash);
        let before = f.vault();
        let left = TTL_THRESHOLD - 1;
        f.env
            .ledger()
            .set_sequence_number(f.env.ledger().sequence() + TTL_BUMP - left);
        if duplicate_add {
            c.add_recipient(&f.owner, &f.agent, &f.merchant);
        } else {
            assert!(!c.remove_recipient(&f.owner, &f.agent, &f.rogue));
        }
        assert_eq!(f.contract_event_count(), 0);
        assert_eq!(f.vault(), before);
        assert_eq!(f.ttls(&hash), (TTL_BUMP, TTL_BUMP, left));
    }
}

#[test]
fn every_writer_requires_authorization_but_queries_are_public() {
    let f = setup();
    let c = f.contract();
    let (o, a, m) = (&f.owner, &f.agent, &f.merchant);
    let other = Address::generate(&f.env);
    let hash = inv(&f.env, 1);
    let before = (f.vault(), f.balances());
    f.env.set_auths(&[]);
    // Distinguish host authorization failure from a contract policy error.
    let denied = Err(soroban_sdk::InvokeError::Abort);
    assert_eq!(
        c.try_create_vault(
            o,
            &other,
            &f.token_id,
            &0,
            &1,
            &1,
            &Vec::new(&f.env),
            &DAY_LEDGERS
        )
        .unwrap_err(),
        denied
    );
    assert_eq!(
        c.try_update_policy(o, a, &1, &1, &DAY_LEDGERS).unwrap_err(),
        denied
    );
    assert_eq!(c.try_add_recipient(o, a, &f.rogue).unwrap_err(), denied);
    assert_eq!(c.try_freeze(o, a).unwrap_err(), denied);
    assert_eq!(c.try_unfreeze(o, a).unwrap_err(), denied);
    assert_eq!(c.try_remove_recipient(o, a, m).unwrap_err(), denied);
    assert_eq!(c.try_pay_invoice(o, a, m, &1, &hash).unwrap_err(), denied);
    assert_eq!(
        c.try_pay_invoice_strict(o, a, m, &1, &hash).unwrap_err(),
        denied
    );
    assert_eq!(c.try_deposit(o, a, &1).unwrap_err(), denied);
    assert_eq!(c.try_withdraw(o, a, &1).unwrap_err(), denied);
    assert_eq!(c.try_close_vault(o, a).unwrap_err(), denied);
    assert_eq!((f.vault(), f.balances()), before);
    assert_eq!(c.get_daily_spent(o, a), 0);
    assert!(!c.is_invoice_used(o, a, &hash));
    assert_eq!(c.try_get_vault(o, &other), Err(Ok(Error::VaultNotFound)));
}

#[test]
fn contract_address_sac_balances_can_settle_the_last_unit_at_i128_max() {
    let f = setup();
    let c = f.contract();
    // The SDK generates contract addresses. Classic Stellar accounts have smaller limits.
    let (o, a, m) = (&f.owner, &f.agent, &f.merchant);
    let max = i128::MAX;
    f.asset_admin().mint(o, &(max - 500 * STROOPS));
    assert_eq!(c.deposit(o, a, &(max - 200 * STROOPS)), max);
    c.update_policy(o, a, &max, &max, &DAY_LEDGERS);
    assert_eq!(
        c.pay_invoice_strict(o, a, m, &(max - 1), &inv(&f.env, 1)),
        1
    );
    assert_eq!(
        c.pay_invoice(o, a, m, &1, &inv(&f.env, 2)),
        PaymentOutcome::Executed(0)
    );
    assert_eq!(c.get_daily_spent(o, a), max);
    assert_eq!(f.balances(), [0, 0, max]);
}

#[test]
fn replay_lock_survives_its_original_live_until_in_the_sdk_host() {
    let f = setup();
    let c = f.contract();
    let (o, a, m) = (&f.owner, &f.agent, &f.merchant);
    let hash = inv(&f.env, 1);
    c.pay_invoice_strict(o, a, m, &1, &hash);
    let live_until = f.env.ledger().sequence() + f.ttls(&hash).2;
    // Renew the vault and instance separately, leaving the original invoice untouched.
    f.env.ledger().set_sequence_number(live_until - 1);
    c.update_policy(o, a, &1, &1, &(live_until + 2));
    assert_eq!(f.ttls(&hash), (TTL_BUMP, TTL_BUMP, 1));
    f.env.ledger().set_sequence_number(live_until + 1);
    assert_eq!(
        c.pay_invoice(o, a, m, &1, &hash),
        PaymentOutcome::Blocked(PolicyViolation::InvoiceReplay)
    );
    assert!(c.is_invoice_used(o, a, &hash));
    assert_eq!(c.get_daily_spent(o, a), 0);
    assert_eq!(f.vault().balance, 200 * STROOPS - 1);
}

#[test]
fn empty_allowlist_denies_until_added_and_close_reclaims_while_frozen_and_expired() {
    let f = setup();
    let c = f.contract();
    let (o, m) = (&f.owner, &f.merchant);
    let a = Address::generate(&f.env);
    let hash = inv(&f.env, 4);
    let expiry = f.env.ledger().sequence() + 1;
    c.create_vault(o, &a, &f.token_id, &0, &1, &1, &Vec::new(&f.env), &expiry);
    assert_eq!(c.deposit(o, &a, &2), 2);
    assert_eq!(
        c.pay_invoice(o, &a, m, &1, &hash),
        PaymentOutcome::Blocked(PolicyViolation::RecipientNotAllowed)
    );
    c.add_recipient(o, &a, m);
    assert_eq!(c.pay_invoice_strict(o, &a, m, &1, &hash), 1);
    c.freeze(o, &a);
    f.env.ledger().set_sequence_number(expiry);
    assert_eq!(c.close_vault(o, &a), 1);
    assert_eq!(c.try_close_vault(o, &a), Err(Ok(Error::VaultNotFound)));
    assert_eq!(c.try_get_daily_spent(o, &a), Err(Ok(Error::VaultNotFound)));
    assert!(c.is_invoice_used(o, &a, &hash));
    assert_eq!(f.balances(), [300 * STROOPS - 1, 200 * STROOPS, 1]);
}
