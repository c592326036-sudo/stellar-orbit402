# Orbit402 engineering audit

**29 December 2026 · Local verification passed · Public contract interface unchanged**

The owner funds a vault and limits one agent’s spending. A committed `pay_invoice` can report a denial. Record settlement only after the transaction commits and returns `Executed`, or the strict entrypoint succeeds.

## Verification

| Check | Result |
|---|---|
| Original source | 19/19 native tests passed before changes |
| Final Rust suite | **35/35 native and 35/35 optimized Wasm** in the Soroban host. Same 19 original and 16 new tests, zero ignored or filtered |
| Compatibility | Identical exports, CLI interface JSON and all 7,528 bytes of `contractspecv0`. 14 functions, 10 events and 4 public data types |
| Console | **4/4 Node tests**, JavaScript syntax and Rust formatting passed. Chromium at 1440×900 and 375×812 showed no console errors, page errors, external sandbox requests or horizontal overflow |

**Tested artifact** · 18,049 bytes, optimized `wasm32v1-none` output from Stellar CLI 30.1.0. SHA-256 `278c0a3752340f7ad8f6da1cc5f74c49bdc9617c666819097a54f0f04ad8b01e`.

## What changed

- **Storage lifetime.** A duplicate allowlist addition renewed the vault to 518,400 ledgers but left the instance at 120,959. The regression failed on both original builds. Successful additions and removals now check both lifetimes even when membership stays unchanged. No-op edits emit no membership event. Renewal can incur rent.
- **Console accuracy.** The simulator now rejects sub-cent input before it can consume an invoice, uses integer hundredths for spend calculations and keeps the shared ledger monotonic across vaults. Strict denials add no event. The UI labels local activity as simulated.

## Invariants checked

| Area | Evidence and boundaries |
|---|---|
| Escrow and arithmetic | For each tested asset, deposits equaled payments plus recoveries plus remaining escrow. Cases include two owners, agents and assets, zero initial funding, full withdrawal, one base unit, `i128::MIN`, exact `i128::MAX` with contract addresses and hard errors on overflow. |
| Authority | All 11 writers rejected missing authorization. All three getters remained public. Tests match explicit [authorization trees](https://developers.stellar.org/docs/learn/fundamentals/contract-development/authorization) for owner deposits and strict agent payments. Owners can reclaim frozen or expired balances subject to asset rules. |
| Policy and events | One test clears seven overlapping conditions in order — frozen, expired, unlisted, replay, per-payment limit, daily limit, balance. Both entrypoints preserve denied state. Tests check exact event fields, strict errors and [event rollback](https://developers.stellar.org/docs/learn/fundamentals/stellar-data-structures/events). |
| Time and replay | Effective spend resets at ledger 17,280. Policy edits preserve spend. Payments stop at `sequence >= expiry_ledger`. Owner–agent invoice locks survive closure, recreation and simulated expiry. Tests measure TTL above, at and below the renewal threshold, including reads and strict rollback. |
| External calls | All five transfer paths record effects before token calls. Asset failures rolled back creation, deposit, payment, withdrawal and closure. Re-entry review covered call order and [Soroban host rules](https://developers.stellar.org/docs/learn/fundamentals/contract-development/contract-interactions/cross-contract). No adversarial callback tests were run. |

Reviewed all [contract source](contracts/orbit_firewall/src/lib.rs), [original tests](contracts/orbit_firewall/src/test.rs), [added regressions](contracts/orbit_firewall/src/test/invariants.rs), web files, QA scripts and integration instructions. The repository has no settlement backend. Horizon and RPC inspection are read-only. The HTTP-402 flow is a custom integration example.

## Reproduce locally

Use Rust 1.99.1 with the Wasm target, locked SDK 30.1.0, host 30.0.1, Node 24.18.1 and Python 3.12 with Playwright 1.66 and Chromium. Run in a fresh PowerShell session from the repository root. The browser script refreshes four QA screenshots. The recorded run redirected them to a separate folder.

```powershell
cargo fmt --all -- --check
cargo test --locked
stellar contract build --locked --out-dir target/orbit402
$env:ORBIT402_TEST_WASM = (Resolve-Path target/orbit402/orbit_firewall.wasm).Path
try {
    Get-FileHash -Algorithm SHA256 $env:ORBIT402_TEST_WASM
    cargo test --locked
} finally {
    Remove-Item Env:ORBIT402_TEST_WASM
}
node --check web/app.js
node --test
python qa/verify_orbit402.py
```

**Release boundary.** This functional review used SDK identities and exact-transfer asset fixtures. Fixed windows allow spending on both sides of a boundary. Callers supply stable invoice IDs. Testnet deployment, signing, receipt reconciliation and [archival restoration fees](https://developers.stellar.org/docs/build/guides/archival/keep-data-alive) remain unverified. Production approval and independent security certification are outside this review.
