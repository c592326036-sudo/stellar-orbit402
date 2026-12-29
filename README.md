# Orbit402 — Delegated-Escrow AI Agent Payment Firewall on Stellar Soroban

> **Give your agent a budget while keeping your master key in custody. Soroban enforces recipient lists, spending limits and per-vault invoice locks.**

Orbit402 is an open-source **policy-enforced settlement contract** for HTTP-402 AI agent payment flows, built in `#![no_std]` Rust on **Stellar Soroban** (`soroban-sdk = "30.0.0"`, `wasm32v1-none`) for **DoraHacks — Stellar Hacks: Full Orbit 2026**.

- **Live Console URL** · https://starfable.ai/orbit402/ (pre-wired to query live Soroban Testnet RPC `getEvents` on our deployed contract).
- **Live Stellar Testnet Contract ID** · `CBA7RYBUX2FEWMRR2CW5KMXTTD4OBCR6CRPLDPHRIYTR4LASP3VNERP5` ([Stellar Expert Explorer](https://stellar.expert/explorer/testnet/contract/CBA7RYBUX2FEWMRR2CW5KMXTTD4OBCR6CRPLDPHRIYTR4LASP3VNERP5))
- **Verified Live Testnet Transactions**:
  - WASM Upload: `2bafb116ea11e1f194142c37b1c1c1bda4b5f5ab60fdb36b0662a5bebe611e5e`
  - Contract Deploy: `3eb6a4384a193101d695c84be0b6dc554d9a2b8c2583af67b83ea0bf6bdd87ba`
  - `create_vault` (10 XLM escrow, 2 XLM per-tx cap, 5 XLM daily cap): `879c93a8208232bdd6d7f768038cbb8a8a91cd8c632db56139c88eff1bdadb87`
  - `pay_invoice` Approved (`1 XLM` → `Executed(90000000)`): `eba30ed951bf3c80a41e23b7e6c986675acf812c02059d79fd12537d80ed57d5`
  - `pay_invoice` Blocked Over-Cap (`3 XLM > 2 XLM` → `Blocked(ExceedsPerTxLimit)` + immutable `PolicyBlocked` event): `de40c1303622c252707a345f7beb120d5c059aefc8735162f6b4075d18f08bc8`
  - `pay_invoice` Blocked Unallowlisted Recipient (`Blocked(RecipientNotAllowed)` + immutable `PolicyBlocked` event): `807a9d4bd2d2df7a615e5de533b51dd3df01569d87c063c99dc1d9f4e6bf8bc7`
- **Contract Verification** · 35/35 Rust tests passed natively and the same 35/35 passed against optimized Wasm (`orbit_firewall.wasm`, 18,049 bytes). See the [engineering audit and reproduction steps](AUDIT.md) and [Testnet CLI guide](DEPLOY_TESTNET.md).

---

## Architecture

```mermaid
flowchart LR
    Owner["Owner Wallet<br/>(Master Key in Cold Custody)"] -->|create_vault / deposit / update_policy<br/>add/remove_recipient / freeze / withdraw / close_vault| Firewall["OrbitFirewall<br/>(Stellar Soroban Contract)"]
    Agent["Autonomous AI Agent<br/>(Bounded Signer Key Only)"] -->|pay_invoice(owner, agent, recipient,<br/>amount, invoice_hash)| Firewall
    API["HTTP-402 API / Tool<br/>(Allowlisted Vendor)"] -.->|402 Challenge + SHA-256 invoice_hash| Agent
    Firewall -->|7-Gate Policy Check Pass<br/>SEP-41 Transfer + PaymentExecuted| API
    Firewall -.->|Policy Violation<br/>Zero Transfer + PolicyBlocked Event| Telemetry["On-Chain Audit Stream<br/>(Soroban RPC / Indexers)"]
```

### Why `pay_invoice` Returns `Ok(PaymentOutcome::Blocked(reason))`

On Stellar Soroban, returning `Err(_)` or panicking from a top-level invocation rolls back **all ledger writes and emitted contract events**. A firewall that reverts on denial leaves zero on-chain trace of attempted prompt-injection drains or rogue endpoints.

Orbit402 exposes two settlement entrypoints backed by the identical `check_policy()` evaluator:

- **`pay_invoice(...) -> Result<PaymentOutcome, Error>`** — A policy denial returns `Ok(PaymentOutcome::Blocked(reason))` with balances, spend and invoice locks unchanged. The enclosing transaction must commit for `PolicyBlocked` and any TTL renewals to persist. Missing authorization, invalid inputs, absent vaults, arithmetic overflow and token transfer errors take the failure path. **Only `Executed(remaining_balance)` means settlement on a committed invocation.**
- **`pay_invoice_strict(...) -> Result<i128, Error>`** — Wraps `pay_invoice` and returns `Err(Error::from(reason))` for callers that require hard atomic transaction failure.

---

## Deterministic 7-Gate Policy Pipeline

Every agent-signed payout is evaluated in strict order before any balance mutation or SEP-41 transfer (Checks-Effects-Interactions, `overflow-checks = true`, `panic = "abort"`):

| Gate | Violation Code | On-Chain Rule |
|---|---|---|
| 01 | `VaultFrozen` | Owner kill-switch (`freeze(owner, agent)`) halts agent payouts immediately while keeping owner `withdraw()` and `close_vault()` open |
| 02 | `VaultExpired` | Rejects when `env.ledger().sequence() >= vault.expiry_ledger` |
| 03 | `RecipientNotAllowed` | Recipient must appear in `vault.allowed_recipients` (deduplicated, rejects contract self-address, capped at `MAX_ALLOWLIST_LEN = 32`) |
| 04 | `InvoiceReplay` | Persistent `DataKey::InvoiceUsed(owner, agent, invoice_hash)` prevents duplicate settlement without cross-agent griefing and survives `close_vault()` |
| 05 | `ExceedsPerTxLimit` | Single invoice cannot exceed `vault.max_per_tx` |
| 06 | `ExceedsDailyLimit` | Fixed-window ledger-day bucket keyed by `sequence / DAY_LEDGERS` (`17_280` ledgers, ~24h at ~5s/ledger) resets autonomously with zero off-chain cron |
| 07 | `InsufficientBalance` | Isolated per-`(owner, agent)` vault balance prevents cross-vault drain |

### Complete Lifecycle Telemetry (10 Structured `#[contractevent]` Types)

`VaultCreated`, `VaultDeposited`, `PolicyUpdated`, `RecipientAdded`, `RecipientRemoved`, `PaymentExecuted`, `PolicyBlocked`, `VaultFrozen`, `VaultWithdrawn`, `VaultClosed`.

A successful write checks the instance TTL and the touched vault's TTL, including idempotent allowlist edits. Closure deletes the vault. Settlement extends the new invoice lock independently. At or below `120_960` ledgers remaining the contract requests a target of `518_400`. `get_vault`, `get_daily_spent` and `is_invoice_used` request no extension. After rollover `get_vault` still shows the last stored bucket until the next settlement. Use `get_daily_spent` for current spend.

---

## Threat Model & Known Limitations

| Threat | On-Chain Control | Honest Residual Risk |
|---|---|---|
| **Prompt Injection / Rogue Merchant** | `allowed_recipients` + `max_per_tx` + `daily_limit` | Agent can still overpay an *allowlisted* vendor up to remaining caps until frozen |
| **Retry Loop / Double-Spend** | Persistent `InvoiceUsed(owner, agent, invoice_hash)` idempotency lock | `invoice_hash` is supplied by caller; only stops duplicate hashes (not freshly generated hashes) |
| **Compromised Agent Private Key** | Strict `owner.require_auth()` on admin rails; `max_per_tx`, `daily_limit`, `expiry_ledger`, `freeze` | Until frozen or expired, attacker can spend up to remaining caps to allowlisted recipients only |
| **Vault Squatting / Front-Running** | Vaults keyed by `(owner, agent)` + `owner.require_auth()`; rejects `owner == agent` | Third party creating `(attacker, agent)` gets an isolated vault and cannot occupy `(owner, agent)` |
| **Cross-agent accounting** | Per-`(owner, agent)` balances and replay namespaces | Use a standard, exact-transfer SAC. Token restrictions can prevent a transfer. Accounting assumes no external removal of escrowed funds. |
| **TTL expiry on invoice locks** | Persistent `InvoiceUsed` entries survive vault closure and remain restorable after archival | Settlement adds a key per invoice. [Restoration](https://developers.stellar.org/docs/build/guides/archival/keep-data-alive) requires transaction support and fees. |
| **Daily Window Boundary Burst** | Fixed-window `sequence / 17_280` bucket (constant state, zero cron) | Spend straddling a window boundary can approach 2x `daily_limit` in a short span; size caps accordingly |

### Comparison

| Capability | Raw Hot Wallet | Multisig Wallet | Off-Chain Facilitator | **Orbit402 (Soroban)** |
|---|---|---|---|---|
| Autonomous agent settlement (no human per tx) | Yes | No | Yes | **Yes** |
| Hard on-chain spend caps & allowlist | No | Manual | Off-chain trust | **Deterministic on-chain** |
| Master key stays in cold custody | No | Partial | Depends on custody | **Yes (delegated escrow)** |
| Persisted on-chain audit log of denied attempts | No | No | Off-chain logs | **Yes (`PolicyBlocked`)** |
| Owner freeze and reclaim while frozen or expired | No | Manual | Trust-dependent | **Yes**, subject to token transfer rules |

---

## HTTP-402 Integration Model (Custom Scheme)

> **Protocol Note:** Orbit402 is a policy-enforced settlement contract for HTTP-402 workflows using a custom settlement scheme — it is **not** yet a drop-in replacement for the standard x402 `exact` transfer scheme. A protocol adapter for standard x402 facilitators is planned roadmap work.

```ts
// Minimal HTTP-402 client loop (custom Orbit402 scheme)
const res = await fetch("https://api.vendor.example/v1/inference", { method: "POST", body });
if (res.status === 402) {
  const challenge = await res.json(); // { recipient, amountStroops, invoiceId, expiresAt }
  const invoiceHash = await sha256Bytes32(canonicalize(challenge));
  // Agent signs ONLY OrbitFirewall::pay_invoice(owner, agent, recipient, amount, invoiceHash)
  const { txHash, outcome } = await invokeOrbitPayInvoice(challenge, invoiceHash);
  if (outcome.tag === "Blocked") throw new Error(`Orbit402 denied: ${outcome.reason}`);
  // Retry request with settlement proof; merchant verifies PaymentExecuted via Soroban RPC
  const paid = await fetch("https://api.vendor.example/v1/inference", {
    method: "POST",
    headers: { "PAYMENT-SIGNATURE": `orbit402 tx=${txHash};hash=${invoiceHash}` },
    body,
  });
}
```

---

## Quick Start & Verification

### 1. Verify native execution, release Wasm and the console

The [audit](AUDIT.md) records the tested versions, artifact hash and PowerShell commands. With Rust 1.99.1, the `wasm32v1-none` target, Stellar CLI 30.1.0 and Node.js available, run the following from the project root in a POSIX shell.

```bash
cargo fmt --all -- --check
cargo test --locked
stellar contract build --locked --out-dir target/orbit402
ORBIT402_TEST_WASM="$PWD/target/orbit402/orbit_firewall.wasm" cargo test --locked
node --check web/app.js
node --test
```

The Wasm run registers the supplied binary in the SDK host with the same asset fixture and assertions. Leave `ORBIT402_TEST_WASM` unset for native tests. Browser QA additionally requires Python Playwright with Chromium.

### 2. Launch the Interactive Web Console (Zero Dependencies)

```bash
python -m http.server 8080 --directory web
```

The hosted console can have a different revision. Use the local checkout for verification.

- **Local policy simulator** · Two agent vaults, six drills, fixed ledger-day windows and two-decimal amounts. The event table is local simulation history. The browser does not sign or submit payments.
- **Live Testnet Inspector:** Read-only queries to `https://horizon-testnet.stellar.org` (latest ledger & account balances) and `https://soroban-testnet.stellar.org` (`getLatestLedger` + `getEvents` for any deployed `C...` Contract ID), plus graceful Freighter wallet detection.
- **Browser QA** · `python qa/verify_orbit402.py` checks the sandbox in desktop and mobile Chromium and refreshes the four images under `qa/`.

### 3. Build Wasm & Deploy to Stellar Testnet

See [DEPLOY_TESTNET.md](DEPLOY_TESTNET.md) for the locked build, Testnet deployment, XLM SAC lookup and the vault lifecycle commands.

---

## License

MIT License — see [LICENSE](LICENSE).
