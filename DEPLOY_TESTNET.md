# Deploying Orbit402 to Stellar Testnet

The [local verification](AUDIT.md) used Stellar CLI 30.1.0 and `soroban-sdk` 30.1.0 from `Cargo.lock` targeting `wasm32v1-none`. Deployment and funding are separate Testnet operations.

---

## 1. Prerequisites

1. Install Rust with the `wasm32v1-none` target. The verified build used Rust 1.99.1.
   ```bash
   rustup target add wasm32v1-none
   ```
2. **Stellar CLI v30+** (`stellar --version` should report `>= 30.0.0`).
3. Verify your local test suite passes before deployment:
   ```bash
   cargo test --locked
   ```

---

## 2. Generate & Fund Testnet Accounts

Create separate keys for the **owner** (treasury custodian), **agent** (bounded hot signer), and **merchant** (allowlisted API vendor):

```bash
stellar keys generate owner --network testnet --fund
stellar keys generate agent --network testnet --fund
stellar keys generate merchant --network testnet --fund

OWNER_ADDR=$(stellar keys address owner)
AGENT_ADDR=$(stellar keys address agent)
MERCHANT_ADDR=$(stellar keys address merchant)
```

---

## 3. Build & Deploy `OrbitFirewall`

```bash
stellar contract build --locked --out-dir target/orbit402
```

Use the CLI output file for [local Wasm verification](AUDIT.md) and for deployment. Confirm its digest before deploying.

**macOS / Linux:**
```bash
stellar contract deploy \
  --wasm target/orbit402/orbit_firewall.wasm \
  --source-account owner \
  --network testnet \
  --alias orbit402
```

**Windows (PowerShell):**
```powershell
stellar contract deploy `
  --wasm target/orbit402/orbit_firewall.wasm `
  --source-account owner `
  --network testnet `
  --alias orbit402
```

Record the printed Contract ID (`C...`). In the web console, **Testnet → Deployed OrbitFirewall Contract ID** queries the recent event count and fills in a CLI invocation. The sandbox ledger and event table stay local.

---

## 4. Obtain the Native XLM Stellar Asset Contract (SAC) Address

```bash
XLM_SAC=$(stellar contract id asset --asset native --network testnet)
echo "XLM SAC: $XLM_SAC"
```

*(For Testnet USDC, pass `--asset USDC:<TESTNET_ISSUER>` instead of `native`.)*

---

## 5. Fetch Current Ledger & Create a Bounded Agent Vault

Query the latest Testnet ledger sequence so `expiry_ledger` is in the future (e.g., `+51,840` ledgers ≈ 3 days):

```bash
CURRENT_LEDGER=$(curl -s "https://horizon-testnet.stellar.org/ledgers?order=desc&limit=1" \
  | python3 -c "import sys,json; print(json.load(sys.stdin)['_embedded']['records'][0]['sequence'])")
EXPIRY_LEDGER=$((CURRENT_LEDGER + 51840))
echo "Current: $CURRENT_LEDGER | Expiry: $EXPIRY_LEDGER"
```

Create an isolated `(owner, agent)` vault funded with `200 XLM` (`2_000_000_000` stroops), `max_per_tx = 25 XLM`, and `daily_limit = 50 XLM`:

```bash
stellar contract invoke \
  --id orbit402 \
  --source-account owner \
  --network testnet \
  -- \
  create_vault \
  --owner "$OWNER_ADDR" \
  --agent "$AGENT_ADDR" \
  --token "$XLM_SAC" \
  --initial_deposit 2000000000 \
  --max_per_tx 250000000 \
  --daily_limit 500000000 \
  --allowed_recipients "[\"$MERCHANT_ADDR\"]" \
  --expiry_ledger "$EXPIRY_LEDGER"
```

---

## 6. Test Happy Path & Firewall Denial On-Chain

### Valid invoice payment (12 XLM) — emits `PaymentExecuted`

```bash
INV_HASH="0000000000000000000000000000000000000000000000000000000000000001"

stellar contract invoke \
  --id orbit402 \
  --source-account agent \
  --network testnet \
  -- \
  pay_invoice \
  --owner "$OWNER_ADDR" \
  --agent "$AGENT_ADDR" \
  --recipient "$MERCHANT_ADDR" \
  --amount 120000000 \
  --invoice_hash "$INV_HASH"
```

After a successful submission, expect `Executed(1880000000)` with 188 XLM remaining. Check the committed `PaymentExecuted` event against the intended invoice.

### Replay same invoice — returns `Blocked(InvoiceReplay)` and emits `PolicyBlocked`

Re-run the same invocation with the same `$INV_HASH`. The expected outcome is `Blocked(InvoiceReplay)`. A committed denial records `PolicyBlocked` with zero balance movement.

### Over per-tx limit (30 XLM) — returns `Blocked(ExceedsPerTxLimit)`

```bash
INV_HASH_2="0000000000000000000000000000000000000000000000000000000000000002"

stellar contract invoke \
  --id orbit402 \
  --source-account agent \
  --network testnet \
  -- \
  pay_invoice \
  --owner "$OWNER_ADDR" \
  --agent "$AGENT_ADDR" \
  --recipient "$MERCHANT_ADDR" \
  --amount 300000000 \
  --invoice_hash "$INV_HASH_2"
```

### Emergency Kill-Switch, Owner Withdrawal & Vault Closure

```bash
# Freeze agent immediately (owner signature required)
stellar contract invoke --id orbit402 --source-account owner --network testnet -- \
  freeze --owner "$OWNER_ADDR" --agent "$AGENT_ADDR"

# Partial withdraw while frozen (works even while frozen or expired)
stellar contract invoke --id orbit402 --source-account owner --network testnet -- \
  withdraw --owner "$OWNER_ADDR" --agent "$AGENT_ADDR" --amount 1000000000

# Close vault completely, reclaiming remaining balance while preserving replay locks
stellar contract invoke --id orbit402 --source-account owner --network testnet -- \
  close_vault --owner "$OWNER_ADDR" --agent "$AGENT_ADDR"
```

---

## 7. Security Notes

- Never commit `.env`, secret keys (`S...`), or local `~/.config/stellar/identity/` files to Git.
- Only use standard Stellar Asset Contracts (SAC) without fee-on-transfer or surprise balance mutations.
- Always verify allowlisted `recipient` addresses before funding mainnet vaults.
- For callers or facilitators requiring an atomic Soroban transaction failure on policy denial, invoke `pay_invoice_strict` instead of `pay_invoice`.
