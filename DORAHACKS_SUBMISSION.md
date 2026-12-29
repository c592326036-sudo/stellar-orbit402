# DoraHacks Submission Kit — Orbit402 (Stellar Hacks: Full Orbit 2026)

> English submission copy for the local build reviewed on 2026-12-29. See the [engineering report](AUDIT.md) for the exact scope. Confirm the hosted build separately before recording a demo.

---

## Project Name

**Orbit402 — Delegated-Escrow AI Agent Payment Firewall on Stellar Soroban**

## Tagline (One-Liner · 150 chars)

Give AI agents a budget on Stellar. Soroban vaults enforce spend limits, approved recipients and invoice locks, with events for policy denials.

## Live Demo URL

`https://starfable.ai/orbit402/`

## Project Description (Copy-Paste into DoraHacks)

Autonomous AI agents can now discover paid APIs, receive HTTP `402 Payment Required` challenges, and settle micro-invoices in seconds. Handing an agent a funded wallet private key turns a single prompt injection, retry bug, or key leak into total treasury drain.

**Orbit402** solves this at the smart contract layer on **Stellar Soroban** (`#![no_std]` Rust, `soroban-sdk = "30.0.0"`, `wasm32v1-none`, `overflow-checks = true`, `panic = "abort"`):

- **Delegated escrow** — An owner authorizes each `(owner, agent)` vault and chooses its asset. Another owner can use the same agent independently. Freeze and expiry stop agent payments. The owner can still request withdrawal or closure, subject to the token's transfer rules.
- **Deterministic 7-Gate Policy Pipeline:** Every agent-signed payout clears seven on-chain gates in strict Checks-Effects-Interactions order: `VaultFrozen` -> `VaultExpired` -> `RecipientNotAllowed` (deduplicated, max 32, rejects self-contract lockup) -> `InvoiceReplay` -> `ExceedsPerTxLimit` -> `ExceedsDailyLimit` (fixed-window ledger-day bucket `sequence / 17_280` with zero off-chain cron) -> `InsufficientBalance`.
- **Two denial modes** — A committed `pay_invoice` denial records a typed `PolicyBlocked` event with no change to balances, spend or invoice locks. `pay_invoice_strict` returns a contract error on the same denial, rolling back the event.
- **Persistent Replay Protection That Survives Closure:** `InvoiceUsed(owner, agent, invoice_hash)` lives in Soroban `persistent()` storage (archived on TTL expiry rather than deleted) and is intentionally retained by `close_vault()`, preventing post-closure replay without enabling cross-agent hash griefing.
- **Lifecycle events and storage** — Ten typed events cover vault creation, deposits, policy changes, allowlist changes, payments, denials, freezing, withdrawal and closure. Writes check the remaining lifetime of the instance and live vault. Each settled invoice has its own persistent entry.
- **Interactive console** — Two simulated vaults demonstrate seven gates and six drills using two-decimal amounts. The separate read-only inspector supports Horizon Testnet and Soroban RPC queries. All sandbox events and transfers remain local.

### Verification & Honest Boundaries

- **Contract verification** — 35/35 tests passed natively and the same 35/35 passed on optimized Wasm in the Soroban host. The suite checks all 11 writing entrypoints, exact cap and expiry boundaries, event contents, failed transfer rollback, replay scope and storage lifetime. The binary interface is unchanged. Rust 1.99.1, Stellar CLI 30.1.0 and `soroban-sdk` 30.1.0 were used.
- **Console verification** — Four Node tests passed. Headless Playwright checked desktop 1440×900 and mobile 375×812 with zero observed console errors, page errors, external sandbox requests or horizontal overflow.
- **Honest Scope:** Orbit402 is a custom policy-enforced settlement scheme for HTTP-402 flows (not yet a drop-in adapter for the standard x402 `exact` facilitator scheme). The contract has not undergone an external third-party security audit. Reproducible Stellar CLI v30 Testnet deployment commands are documented in `DEPLOY_TESTNET.md`.

## Tech Stack / Tags

`Stellar` · `Soroban` · `Rust` · `soroban-sdk 30` · `SEP-41` · `HTTP-402` · `AI Agents` · `DeFi Security` · `Vanilla JS` · `Zero-CDN`

---

## 90-Second Demo Video Script (Voiceover + Screen Cues)

**[0:00 – 0:15] Problem & Hook (Hero Fold at `https://starfable.ai/orbit402/`)**
> "AI agents are starting to pay APIs autonomously over HTTP 402. Hand an agent a funded private key and one prompt injection or retry loop drains your entire treasury. Orbit402 gives your AI agent a bounded Soroban budget — never your master key."

**[0:15 – 0:32] Owner Policy Plane (Left Panel)**
> "The owner sets a budget for each agent. This simulated Research Agent has 200 USDC, a 25 USDC invoice limit, 50 USDC per fixed ledger day, two approved vendors and a three-day expiry. The owner selects the asset when creating the vault."

**[0:32 – 0:54] 10-Second Firewall Drills (Right Panel + Event Stream)**
> "A simulated 12 USDC invoice leaves 188. A 32 USDC request exceeds the single-payment limit. The firewall rejects an unlisted vendor and a repeat invoice. The local table shows what the contract would emit. When a pay_invoice denial commits on-chain, it records PolicyBlocked without moving tokens."

**[0:54 – 1:12] Day Reset, Kill-Switch & Strict Mode**
> "Breach the 50 USDC daily cap — blocked. Click `Advance +1 Day` (+17,280 ledgers) and the fixed-window bucket resets with zero cron keeper. Hit `Freeze Vault` — the owner kill-switch halts all agent spend immediately while owner `withdraw()` and `close_vault()` stay open. Need atomic failure? Switch to `pay_invoice_strict` and watch it revert."

**[1:12 – 1:30] Testnet Inspector, Wasm verification and close**
> "The inspector can read Horizon and Soroban Testnet events. The same 35 tests passed both natively and on compiled Wasm, including transfer rollback, authorization and invoice locks that survive vault closure. Orbit402 gives agents spending limits while owners retain control."

---

## Judge Q&A Cheat Sheet (8 Hard Technical Questions)

1. **Can an attacker squat on an agent's vault before the legitimate owner creates one?**
   No. Vaults are keyed by `(owner, agent)` and creation requires `owner.require_auth()`. An attacker naming your agent creates an isolated vault under `(attacker, agent)` and cannot occupy, overwrite, or spend from `(owner, agent)`. We also reject `owner == agent` and cover anti-squatting in unit tests.

2. **Why does `pay_invoice` return `Ok(PaymentOutcome::Blocked)` instead of `Err`?**
   A top-level error rolls back contract events. `Ok(Blocked(reason))` lets a successful transaction record `PolicyBlocked` and renew storage while keeping principal, daily spend and invoice locks unchanged. Integrators must check `PaymentOutcome`. The strict entrypoint returns an error on denial.

3. **Can a settled invoice be replayed after storage TTL expires or after closing a vault?**
   A settled identifier remains reserved to its `(owner, agent)` pair across closure and recreation. Persistent entries can be restored after expiry. The local SDK test advances past the original lifetime. Network restore lists and fees still need Testnet verification.

4. **What is the worst-case blast radius if an agent's private key is stolen?**
   The attacker can only pay allowlisted recipients, capped by `max_per_tx`, the daily limit, vault balance, and `expiry_ledger` until the owner invokes `freeze()` or `withdraw()`. Because `invoice_hash` is caller-supplied, it acts as an idempotency key against retry loops rather than key-theft detection; hard caps, allowlists, and owner kill-switches bound the actual financial loss.

5. **Is Orbit402 drop-in compatible with standard x402 facilitators?**
   Not yet. Orbit402 implements a custom policy-enforced settlement scheme for HTTP-402 workflows rather than the standard x402 `exact` SEP-41 transfer scheme. Standard x402 facilitators will not accept it unmodified; a protocol adapter is planned roadmap work.

6. **What is the trade-off of your fixed-window daily limit (`sequence / 17_280`)?**
   A fixed ledger-day bucket requires constant O(1) storage and zero off-chain cron keepers. Its known trade-off is boundary bursting: an agent can spend up to one full daily cap right before a window rollover and another right after (approaching 2x over a short interval). Owners should size `daily_limit` accordingly while `max_per_tx`, allowlists, and balance still apply.

7. **Which parts of the web console are live vs. simulated?**
   The policy builder, payments, six drills and event table are local simulations. The inspector can query Horizon and Soroban RPC for account information and a count of recent contract events. Freighter can supply an address. The page does not submit transactions.

8. **Why build Orbit402 on Stellar Soroban?**
   Soroban's native `Address::require_auth()` cleanly separates owner admin privileges from bounded agent signing without hand-rolled signature verification, while SEP-41 SAC contracts allow atomic policy checks, replay locking, and USDC/XLM settlement in ~5-second finality with low fees. Persistent storage archival semantics also give replay locks safer long-term guarantees than ephemeral storage.
