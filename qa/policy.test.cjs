"use strict";

const test = require("node:test");
const assert = require("node:assert/strict");
const { evaluatePolicy, parseInvoiceAmount } = require("../web/app.js");

function vault() {
  return {
    frozen: false, expiryLedger: 17_281, dayIndex: 0,
    allowlist: [{ addr: "merchant" }], usedInvoices: new Set(),
    maxPerTx: 25, dailyLimit: 50, dailySpent: 0, balance: 200
  };
}

test("invoice form accepts positive, representable multiples of 0.01", () => {
  for (const raw of ["", "0", "-0.01", "0.001", "1.005", "NaN", "Infinity", "1e30"]) {
    assert.equal(parseInvoiceAmount(raw), null, raw);
  }
  for (const raw of ["0.01", "0.29", "12.00", "19.90", 25]) {
    assert.equal(parseInvoiceAmount(raw), Number(raw));
  }
});

test("first-match order agrees with the Rust seven-gate scenario", () => {
  const v = { ...vault(), frozen: true, expiryLedger: 1000, allowlist: [],
    usedInvoices: new Set(["paid"]), maxPerTx: 1, dailyLimit: 1, dailySpent: 1, balance: 0 };
  const decide = (amount, id) => evaluatePolicy(v, "merchant", amount, id, 1000);
  assert.equal(decide(2, "paid"), "VaultFrozen");
  v.frozen = false;
  assert.equal(decide(2, "paid"), "VaultExpired");
  v.expiryLedger++;
  assert.equal(decide(2, "paid"), "RecipientNotAllowed");
  v.allowlist.push({ addr: "merchant" });
  assert.equal(decide(2, "paid"), "InvoiceReplay");
  assert.equal(decide(2, "new"), "ExceedsPerTxLimit");
  assert.equal(decide(1, "new"), "ExceedsDailyLimit");
  v.dailyLimit = 2;
  assert.equal(decide(1, "new"), "InsufficientBalance");
  v.balance = 1;
  assert.equal(decide(1, "new"), null);
});

test("exact decimal cap and balance are inclusive", () => {
  const v = { ...vault(), dailySpent: 0.1, dailyLimit: 0.3, maxPerTx: 0.3, balance: 0.2 };
  assert.equal(evaluatePolicy(v, "merchant", 0.2, "a", 1), null);
  assert.equal(evaluatePolicy(v, "merchant", 0.21, "b", 1), "ExceedsDailyLimit");
  assert.equal(v.dailySpent, 0.1);
  assert.equal(v.balance, 0.2);
  assert.equal(v.usedInvoices.size, 0);
});

test("only effective spend resets at the exact ledger boundary", () => {
  const v = vault();
  v.dailySpent = v.dailyLimit;
  v.usedInvoices.add("old");
  assert.equal(evaluatePolicy(v, "merchant", 1, "new", 17_279), "ExceedsDailyLimit");
  assert.equal(evaluatePolicy(v, "merchant", 1, "new", 17_280), null);
  assert.equal(evaluatePolicy(v, "merchant", 1, "old", 17_280), "InvoiceReplay");
  assert.equal(evaluatePolicy(vault(), "merchant", 1, "old", 17_280), null);
  assert.equal(evaluatePolicy(v, "merchant", 1, "new", 17_281), "VaultExpired");
  assert.equal(v.dailySpent, 50);
});
