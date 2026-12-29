/* Orbit402 Interactive Demo Console (Zero Dependencies · Zero External CDNs)
 * Simulates the seven policy gates with two-decimal display amounts,
 * with live read-only Horizon Testnet queries and graceful Freighter detection.
 */

(function () {
  "use strict";

  const DAY_LEDGERS = 17280;
  const MAX_ALLOWLIST_LEN = 32;
  const HORIZON_TESTNET = "https://horizon-testnet.stellar.org";
  const SOROBAN_RPC_TESTNET = "https://soroban-testnet.stellar.org";

  // Valid 56-character Stellar Base32 StrKey addresses (with CRC16-XMODEM checksums)
  const DEFAULT_VENDORS = [
    { label: "OpenInference API", addr: "GBEK6TCY2MLXY5RQ3GNPQ6SESO3X7BC3S2WIT5RA2O2BK54WCCOMUH4E" },
    { label: "Stellar Data Oracle", addr: "GARPEDA3Q2PU22QZQ4WAFIFDN2JH4B4ELUGESXTOE3Q7IOROUJW4MGAM" },
    { label: "VectorVault Cloud", addr: "GB5BMTSLJX3CQMOPENJSBBTY34D5B7Q54BYRJRUG7VRXEMHURIYIVTPP" }
  ];

  const ROGUE_VENDOR = {
    label: "Unapproved Endpoint (Rogue)",
    addr: "GD3Q7RSGKSFWLG7X4APPEWMVVF5RUMCZMMJZY4IJLTXBUDHMSGGTTCXS"
  };

  const OWNER_ADDR = "GDJTZVCVOTMJBIDUWY7AQJNCUEYE64466VFEROTUZTYFRGKTPT5MWPRE";

  function shortAddr(addr) {
    if (!addr || addr.length < 12) return addr || "";
    return addr.slice(0, 5) + "..." + addr.slice(-4);
  }

  function randomHex64() {
    const bytes = new Uint8Array(32);
    if (window.crypto && window.crypto.getRandomValues) {
      window.crypto.getRandomValues(bytes);
    } else {
      for (let i = 0; i < 32; i++) {
        bytes[i] = Math.floor(Math.random() * 256);
      }
    }
    return Array.from(bytes, function (b) {
      return b.toString(16).padStart(2, "0");
    }).join("");
  }

  function fmt(n) {
    return Number(n).toFixed(2);
  }

  // The form accepts multiples of 0.01. Keep decisions in integer hundredths.
  // The contract itself uses i128 token base units.
  function hundredths(n) {
    return Math.round(n * 100);
  }

  function parseInvoiceAmount(raw) {
    const amount = Number(raw);
    const units = hundredths(amount);
    return units > 0 && Number.isSafeInteger(units) && units / 100 === amount ? amount : null;
  }

  function makeInitialState() {
    const baseLedger = 1000;
    return {
      mode: "sandbox",
      ledger: baseLedger,
      activeAgent: "research",
      filter: "ALL",
      lastInvoiceHash: "",
      walletPublicKey: "",
      vaults: {
        research: {
          key: "research",
          name: "Research Agent",
          agent: "GAQ3SFHPU7JDDDZVSSRCZST7KVJOWL6S2TADZUF5QIELTHQYNB5TCJZF",
          token: "USDC",
          balance: 200,
          initialBalance: 200,
          maxPerTx: 25,
          dailyLimit: 50,
          expiryLedger: baseLedger + DAY_LEDGERS * 3,
          frozen: false,
          dayIndex: Math.floor(baseLedger / DAY_LEDGERS),
          dailySpent: 0,
          blockedCount: 0,
          blockedVolume: 0,
          allowlist: [DEFAULT_VENDORS[0], DEFAULT_VENDORS[1]],
          usedInvoices: new Set()
        },
        devops: {
          key: "devops",
          name: "DevOps Agent",
          agent: "GDNN4UXEQJFGGLP5K2WFSO6R5WJY2Q5Z6CWXVSB263ISM7DH6RFERMNB",
          token: "XLM",
          balance: 500,
          initialBalance: 500,
          maxPerTx: 40,
          dailyLimit: 120,
          expiryLedger: baseLedger + DAY_LEDGERS * 7,
          frozen: false,
          dayIndex: Math.floor(baseLedger / DAY_LEDGERS),
          dailySpent: 0,
          blockedCount: 0,
          blockedVolume: 0,
          allowlist: [DEFAULT_VENDORS[2]],
          usedInvoices: new Set()
        }
      },
      events: [
        {
          ledger: baseLedger,
          type: "VaultCreated",
          category: "ADMIN",
          agent: "research",
          recipient: "-",
          amount: "200.00 USDC",
          outcome: "max 25.00 / day 50.00",
          hash: "-"
        },
        {
          ledger: baseLedger,
          type: "VaultCreated",
          category: "ADMIN",
          agent: "devops",
          recipient: "-",
          amount: "500.00 XLM",
          outcome: "max 40.00 / day 120.00",
          hash: "-"
        }
      ]
    };
  }

  let state = makeInitialState();

  function activeVault() {
    return state.vaults[state.activeAgent];
  }

  function currentDayIndex(ledger = state.ledger) {
    return Math.floor(ledger / DAY_LEDGERS);
  }

  function effectiveDailySpent(v, ledger = state.ledger) {
    return currentDayIndex(ledger) > v.dayIndex ? 0 : v.dailySpent;
  }

  function isExpired(v, ledger = state.ledger) {
    return ledger >= v.expiryLedger;
  }

  function isAllowedRecipient(v, addr) {
    return v.allowlist.some(function (item) { return item.addr === addr; });
  }

  function vendorName(v, addr) {
    const found = v.allowlist.find(function (item) { return item.addr === addr; });
    if (found) return found.label;
    if (addr === ROGUE_VENDOR.addr) return "Rogue Endpoint";
    return shortAddr(addr);
  }

  function pushEvent(evt) {
    state.events.unshift(evt);
    if (state.events.length > 60) {
      state.events.pop();
    }
  }

  /* Keep gate precedence aligned with OrbitFirewall::check_policy. */
  function evaluatePolicy(v, recipient, amount, invoiceHash, ledger) {
    if (v.frozen) return "VaultFrozen";
    if (isExpired(v, ledger)) return "VaultExpired";
    if (!isAllowedRecipient(v, recipient)) return "RecipientNotAllowed";
    if (v.usedInvoices.has(invoiceHash)) return "InvoiceReplay";
    if (amount > v.maxPerTx) return "ExceedsPerTxLimit";
    if (hundredths(effectiveDailySpent(v, ledger)) + hundredths(amount) > hundredths(v.dailyLimit)) return "ExceedsDailyLimit";
    if (amount > v.balance) return "InsufficientBalance";
    return null;
  }

  function executeInvoice(recipient, amountRaw, hashRaw, entrypoint) {
    const v = activeVault();
    const amount = parseInvoiceAmount(amountRaw);
    const hash = (hashRaw || "").trim().toLowerCase();

    if (amount === null) {
      setReadout("INVALID INPUT", true, "Error::InvalidAmount\nEnter a positive sandbox amount in steps of 0.01.");
      return false;
    }
    if (!/^[0-9a-f]{64}$/.test(hash)) {
      setReadout("INVALID HASH", true, "Invoice hash must be 64 hex characters (BytesN<32>).\nClick 'New Hash' to generate a random demo identifier.");
      return false;
    }

    state.ledger += 1;
    state.lastInvoiceHash = hash;
    const violation = evaluatePolicy(v, recipient, amount, hash, state.ledger);
    const strictMode = entrypoint === "pay_invoice_strict";

    if (violation) {
      v.blockedCount += 1;
      v.blockedVolume = Number((v.blockedVolume + amount).toFixed(2));

      if (!strictMode) {
        pushEvent({
          ledger: state.ledger,
          type: "PolicyBlocked",
          category: "PolicyBlocked",
          agent: v.key,
          recipient: vendorName(v, recipient),
          amount: fmt(amount) + " " + v.token,
          outcome: "BLOCKED: " + violation,
          hash: hash
        });
      }

      const header = strictMode
        ? "SOROBAN TX REVERTED · Err(Error::" + violation + ")"
        : "HTTP/1.1 403 Firewall Blocked · PaymentOutcome::Blocked(" + violation + ")";
      const note = strictMode
        ? "Simulation only. A strict denial rolls back the event and moves zero tokens."
        : "Simulation only. A committed pay_invoice() denial records PolicyBlocked and moves zero tokens.";

      setReadout("BLOCKED · " + violation, true, [
        header,
        "Agent:     " + shortAddr(v.agent) + " (" + v.name + ")",
        "Recipient: " + vendorName(v, recipient) + " (" + shortAddr(recipient) + ")",
        "Amount:    " + fmt(amount) + " " + v.token + "  |  Invoice: 0x" + hash.slice(0, 12) + "...",
        "Balance:   " + fmt(v.balance) + " " + v.token + " (unchanged)",
        note
      ].join("\n"));

      render();
      return false;
    }

    // Checks-Effects-Interactions mirror
    const day = currentDayIndex();
    const spent = effectiveDailySpent(v);
    v.dayIndex = day;
    v.dailySpent = (hundredths(spent) + hundredths(amount)) / 100;
    v.balance = (hundredths(v.balance) - hundredths(amount)) / 100;
    v.usedInvoices.add(hash);

    pushEvent({
      ledger: state.ledger,
      type: "PaymentExecuted",
      category: "PaymentExecuted",
      agent: v.key,
      recipient: vendorName(v, recipient),
      amount: fmt(amount) + " " + v.token,
      outcome: "OK · left " + fmt(v.balance),
      hash: hash
    });

    const result = fmt(v.balance) + " " + v.token;
    setReadout("EXECUTED · 200 OK", false, [
      "HTTP/1.1 200 OK · " + (strictMode ? "Remaining balance " + result : "PaymentOutcome::Executed(" + result + ")"),
      "Entrypoint: OrbitFirewall::" + entrypoint,
      "Agent:      " + shortAddr(v.agent) + " (" + v.name + ")",
      "Recipient:  " + vendorName(v, recipient) + " (" + shortAddr(recipient) + ")",
      "Simulated:  " + fmt(amount) + " " + v.token + "  |  Daily Used: " + fmt(v.dailySpent) + " / " + fmt(v.dailyLimit),
      "Invoice:    0x" + hash.slice(0, 16) + "... locked against replay."
    ].join("\n"));

    document.getElementById("invoice-hash").value = randomHex64();
    render();
    return true;
  }

  function setReadout(statusText, isBlocked, body) {
    const statusEl = document.getElementById("readout-status");
    const codeEl = document.getElementById("readout-code");
    statusEl.textContent = statusText;
    statusEl.classList.toggle("is-blocked", Boolean(isBlocked));
    codeEl.textContent = body;
  }

  function render() {
    const v = activeVault();
    const spent = effectiveDailySpent(v);
    const expired = isExpired(v);
    const day = currentDayIndex();
    const daysLeft = Math.max(0, Math.ceil((v.expiryLedger - state.ledger) / DAY_LEDGERS));

    // KPIs
    document.getElementById("kpi-balance").firstChild.textContent = fmt(v.balance) + " ";
    document.getElementById("kpi-token-unit").textContent = v.token;
    document.getElementById("kpi-vault-state").textContent = v.frozen
      ? "Status: Frozen by Owner"
      : expired
      ? "Status: Expired"
      : "Status: Active";
    document.getElementById("kpi-daily").firstChild.textContent = fmt(spent) + " ";
    document.getElementById("kpi-daily-cap").textContent = "/ " + fmt(v.dailyLimit);
    document.getElementById("kpi-ledger").textContent =
      "Ledger " + state.ledger.toLocaleString("en-US") + " · Day " + day;
    document.getElementById("kpi-blocked").textContent = String(v.blockedCount);
    document.getElementById("kpi-saved").textContent = fmt(v.blockedVolume) + " " + v.token + " blocked attempt vol.";
    document.getElementById("kpi-replays").textContent = String(v.usedInvoices.size);
    document.getElementById("kpi-expiry").textContent = expired
      ? "Expired at " + v.expiryLedger.toLocaleString("en-US")
      : "Expires ledger " + v.expiryLedger.toLocaleString("en-US");

    // Status dot
    const dot = document.getElementById("runtime-dot");
    dot.classList.toggle("is-frozen", v.frozen || expired);

    // Owner Panel
    document.getElementById("owner-addr-short").textContent = shortAddr(OWNER_ADDR);
    document.getElementById("agent-addr-display").value = shortAddr(v.agent) + " (" + v.name + ")";
    document.getElementById("asset-select").value = v.token;

    const badge = document.getElementById("vault-badge");
    badge.classList.remove("is-frozen", "is-expired");
    if (v.frozen) {
      badge.textContent = "FROZEN";
      badge.classList.add("is-frozen");
    } else if (expired) {
      badge.textContent = "EXPIRED";
      badge.classList.add("is-expired");
    } else {
      badge.textContent = "ACTIVE";
    }

    const maxTxEl = document.getElementById("max-tx-range");
    const dailyEl = document.getElementById("daily-limit-range");
    const expiryEl = document.getElementById("expiry-range");
    maxTxEl.value = String(v.maxPerTx);
    dailyEl.value = String(v.dailyLimit);
    expiryEl.value = String(Math.max(1, Math.min(14, daysLeft || 1)));
    document.getElementById("max-tx-val").textContent = fmt(v.maxPerTx) + " " + v.token;
    document.getElementById("daily-limit-val").textContent = fmt(v.dailyLimit) + " " + v.token;
    document.getElementById("expiry-val").textContent = expired
      ? "Expired (" + v.expiryLedger.toLocaleString("en-US") + ")"
      : "+" + daysLeft + "d (" + v.expiryLedger.toLocaleString("en-US") + ")";

    // Freeze toggle button
    const freezeBtn = document.getElementById("freeze-btn");
    freezeBtn.textContent = v.frozen ? "Unfreeze Vault" : "Freeze Vault (Kill-Switch)";
    freezeBtn.classList.toggle("is-frozen", v.frozen);

    // Allowlist
    document.getElementById("allowlist-count").textContent = String(v.allowlist.length);
    const listEl = document.getElementById("allowlist-items");
    listEl.innerHTML = "";
    if (v.allowlist.length === 0) {
      const empty = document.createElement("div");
      empty.className = "tiny-meta";
      empty.textContent = "No recipients allowlisted (deny-all active).";
      listEl.appendChild(empty);
    } else {
      v.allowlist.forEach(function (item) {
        const row = document.createElement("div");
        row.className = "allow-item";

        const meta = document.createElement("div");
        meta.className = "allow-meta";
        const name = document.createElement("span");
        name.className = "allow-name";
        name.textContent = item.label;
        const addr = document.createElement("span");
        addr.className = "allow-addr";
        addr.textContent = shortAddr(item.addr);
        meta.appendChild(name);
        meta.appendChild(addr);

        const rm = document.createElement("button");
        rm.type = "button";
        rm.className = "allow-remove";
        rm.textContent = "Remove";
        rm.addEventListener("click", function () {
          v.allowlist = v.allowlist.filter(function (x) { return x.addr !== item.addr; });
          state.ledger += 1;
          pushEvent({
            ledger: state.ledger,
            type: "RecipientRemoved",
            category: "ADMIN",
            agent: v.key,
            recipient: item.label,
            amount: "-",
            outcome: "removed from allowlist",
            hash: "-"
          });
          render();
        });

        row.appendChild(meta);
        row.appendChild(rm);
        listEl.appendChild(row);
      });
    }

    // Recipient select in invoice form
    const recSelect = document.getElementById("invoice-recipient");
    const prevRec = recSelect.value;
    recSelect.innerHTML = "";
    v.allowlist.forEach(function (item) {
      const opt = document.createElement("option");
      opt.value = item.addr;
      opt.textContent = item.label + " (Allowlisted)";
      recSelect.appendChild(opt);
    });
    const rogueOpt = document.createElement("option");
    rogueOpt.value = ROGUE_VENDOR.addr;
    rogueOpt.textContent = ROGUE_VENDOR.label;
    recSelect.appendChild(rogueOpt);
    if (prevRec && Array.from(recSelect.options).some(function (o) { return o.value === prevRec; })) {
      recSelect.value = prevRec;
    }

    // Fluid Meters
    const denomBal = Math.max(v.initialBalance, v.balance, 1);
    const balPct = Math.max(0, Math.min(100, (v.balance / denomBal) * 100));
    const dailyPct = Math.max(0, Math.min(100, (spent / Math.max(v.dailyLimit, 1)) * 100));
    document.getElementById("meter-balance-text").textContent =
      fmt(v.balance) + " / " + fmt(denomBal) + " " + v.token;
    document.getElementById("meter-daily-text").textContent =
      fmt(spent) + " / " + fmt(v.dailyLimit) + " " + v.token;
    document.getElementById("meter-balance-bar").style.width = balPct.toFixed(1) + "%";
    const dailyBar = document.getElementById("meter-daily-bar");
    dailyBar.style.width = dailyPct.toFixed(1) + "%";
    dailyBar.classList.toggle("is-critical", dailyPct >= 85);

    // Agent Tabs
    document.querySelectorAll(".agent-tab").forEach(function (tab) {
      const active = tab.getAttribute("data-agent") === state.activeAgent;
      tab.classList.toggle("is-active", active);
      tab.setAttribute("aria-selected", active ? "true" : "false");
    });

    // Entrypoint label
    const fnSel = document.getElementById("contract-fn-select").value;
    document.getElementById("execution-mode-label").textContent =
      fnSel === "pay_invoice_strict" ? "STRICT REVERT MODE" : "AUDIT EVENT MODE";

    // Network badges
    document.getElementById("mode-sandbox-btn").classList.toggle("is-active", state.mode === "sandbox");
    document.getElementById("mode-testnet-btn").classList.toggle("is-active", state.mode === "testnet");
    document.getElementById("horizon-badge").textContent =
      state.mode === "testnet" ? "TESTNET RPC" : "OFFLINE SANDBOX";

    // Event Stream Table
    const tbody = document.getElementById("event-tbody");
    tbody.innerHTML = "";
    const filtered = state.events.filter(function (e) {
      if (state.filter === "ALL") return true;
      return e.category === state.filter;
    });
    filtered.forEach(function (e) {
      const tr = document.createElement("tr");

      const tdLedger = document.createElement("td");
      tdLedger.className = "col-mono";
      tdLedger.textContent = String(e.ledger);

      const tdType = document.createElement("td");
      const pill = document.createElement("span");
      pill.className = "evt-pill " + (
        e.category === "PaymentExecuted"
          ? "evt-executed"
          : e.category === "PolicyBlocked"
          ? "evt-blocked"
          : "evt-admin"
      );
      pill.textContent = e.type;
      tdType.appendChild(pill);

      const tdAgent = document.createElement("td");
      tdAgent.textContent = e.agent;

      const tdRec = document.createElement("td");
      tdRec.textContent = e.recipient;

      const tdAmt = document.createElement("td");
      tdAmt.className = "col-mono";
      tdAmt.textContent = e.amount;

      const tdOut = document.createElement("td");
      tdOut.textContent = e.outcome;

      const tdHash = document.createElement("td");
      tdHash.className = "col-mono";
      tdHash.textContent = e.hash && e.hash.length > 14 ? "0x" + e.hash.slice(0, 10) + "..." : e.hash;

      tr.appendChild(tdLedger);
      tr.appendChild(tdType);
      tr.appendChild(tdAgent);
      tr.appendChild(tdRec);
      tr.appendChild(tdAmt);
      tr.appendChild(tdOut);
      tr.appendChild(tdHash);
      tbody.appendChild(tr);
    });
  }

  /* Subtle ambient star twinkle canvas on Layer 0 */
  function initStarfield() {
    const canvas = document.getElementById("starfield-canvas");
    if (!canvas || !canvas.getContext) return;
    const ctx = canvas.getContext("2d");
    const stars = [];
    let w = 0;
    let h = 0;

    function resize() {
      const dpr = Math.min(window.devicePixelRatio || 1, 2);
      w = window.innerWidth;
      h = window.innerHeight;
      canvas.width = Math.floor(w * dpr);
      canvas.height = Math.floor(h * dpr);
      ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
      stars.length = 0;
      const count = Math.min(68, Math.floor((w * h) / 22000));
      for (let i = 0; i < count; i++) {
        stars.push({
          x: Math.random() * w,
          y: Math.random() * h,
          r: 0.6 + Math.random() * 1.1,
          phase: Math.random() * Math.PI * 2,
          speed: 0.008 + Math.random() * 0.012,
          warm: Math.random() < 0.35
        });
      }
    }

    function tick() {
      ctx.clearRect(0, 0, w, h);
      for (let i = 0; i < stars.length; i++) {
        const s = stars[i];
        s.phase += s.speed;
        const a = 0.12 + 0.36 * (0.5 + 0.5 * Math.sin(s.phase));
        ctx.fillStyle = s.warm
          ? "rgba(246, 227, 176, " + a.toFixed(3) + ")"
          : "rgba(235, 240, 250, " + a.toFixed(3) + ")";
        ctx.beginPath();
        ctx.arc(s.x, s.y, s.r, 0, Math.PI * 2);
        ctx.fill();
      }
      window.requestAnimationFrame(tick);
    }

    resize();
    window.addEventListener("resize", resize);
    tick();
  }

  /* Network & Freighter helpers */
  async function pingLatestLedger() {
    const out = document.getElementById("testnet-ledger-result");
    out.textContent = "Querying Horizon Testnet...";
    try {
      const res = await fetch(HORIZON_TESTNET + "/ledgers?order=desc&limit=1");
      if (!res.ok) throw new Error("HTTP " + res.status);
      const data = await res.json();
      const rec = data && data._embedded && data._embedded.records && data._embedded.records[0];
      if (!rec) throw new Error("No ledger record returned");
      out.textContent = "Ledger #" + rec.sequence + " (" + rec.closed_at + ")";
      document.getElementById("runtime-text").textContent =
        "Horizon Testnet ledger #" + rec.sequence + ". All vault actions and payments remain local simulations.";
    } catch (err) {
      out.textContent = "Unreachable (" + (err && err.message ? err.message : "network error") + ")";
    }
  }

  async function inspectAccount() {
    const pubkey = document.getElementById("horizon-pubkey-input").value.trim();
    const out = document.getElementById("horizon-account-result");
    if (!/^G[A-Z2-7]{55}$/.test(pubkey)) {
      out.textContent = "Enter a valid 56-character Stellar public key starting with G.";
      return;
    }
    out.textContent = "Querying " + shortAddr(pubkey) + " on Horizon Testnet...";
    try {
      const res = await fetch(HORIZON_TESTNET + "/accounts/" + encodeURIComponent(pubkey));
      if (res.status === 404) {
        out.textContent = "Account not funded on Stellar Testnet yet. Fund it via Friendbot first.";
        return;
      }
      if (!res.ok) throw new Error("HTTP " + res.status);
      const data = await res.json();
      const balances = (data.balances || []).map(function (b) {
        return b.asset_type === "native"
          ? Number(b.balance).toFixed(2) + " XLM"
          : Number(b.balance).toFixed(2) + " " + (b.asset_code || "ASSET");
      });
      out.textContent = "Testnet balances: " + (balances.length ? balances.join(" · ") : "none");
    } catch (err) {
      out.textContent = "Horizon query failed: " + (err && err.message ? err.message : "offline");
    }
  }

  async function queryContractEvents() {
    const rawId = document.getElementById("contract-id-input").value.trim().toUpperCase();
    const out = document.getElementById("contract-rpc-result");
    if (!/^C[A-Z2-7]{55}$/.test(rawId)) {
      out.textContent = "Enter a valid 56-character Soroban Contract ID starting with C (Base32 A-Z, 2-7).";
      return;
    }
    const deployEl = document.getElementById("deploy-cmd");
    if (deployEl) {
      deployEl.textContent =
        "stellar contract invoke --id " + rawId +
        " --source-account agent --network testnet -- pay_invoice --owner $OWNER_ADDR --agent $AGENT_ADDR --recipient $MERCHANT_ADDR --amount 120000000 --invoice_hash $INV_HASH";
    }
    out.textContent = "Querying Soroban RPC getEvents for " + shortAddr(rawId) + "...";
    try {
      const latestRes = await fetch(SOROBAN_RPC_TESTNET, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ jsonrpc: "2.0", id: 1, method: "getLatestLedger" })
      });
      if (!latestRes.ok) throw new Error("RPC HTTP " + latestRes.status);
      const latestJson = await latestRes.json();
      const seq = latestJson && latestJson.result && latestJson.result.sequence;
      if (!seq) throw new Error("Missing latest ledger sequence");

      const startLedger = Math.max(1, seq - 5000);
      const evRes = await fetch(SOROBAN_RPC_TESTNET, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({
          jsonrpc: "2.0",
          id: 2,
          method: "getEvents",
          params: {
            startLedger: startLedger,
            filters: [{ type: "contract", contractIds: [rawId] }],
            pagination: { limit: 20 },
            xdrFormat: "json"
          }
        })
      });
      if (!evRes.ok) throw new Error("getEvents HTTP " + evRes.status);
      const evJson = await evRes.json();
      if (evJson.error) throw new Error(evJson.error.message || "RPC error");
      const list = (evJson.result && evJson.result.events) || [];
      out.textContent =
        "Soroban RPC ledger #" + seq + ": found " + list.length +
        " recent event(s) in last 5,000 ledgers for " + shortAddr(rawId) +
        " (RPC retains ~7d of recent events). CLI snippet updated below.";
    } catch (err) {
      out.textContent = "Soroban RPC query failed: " + (err && err.message ? err.message : "offline");
    }
  }

  async function connectFreighter() {
    const label = document.getElementById("wallet-status-label");
    const btn = document.getElementById("connect-wallet-btn");
    try {
      if (!window.freighterApi) {
        label.textContent = "Freighter extension not detected — Sandbox remains active.";
        setReadout("FREIGHTER OPTIONAL", false, [
          "window.freighterApi was not detected in this browser.",
          "Freighter can supply an address for read-only Testnet queries.",
          "All vault actions and payments run locally."
        ].join("\n"));
        return;
      }
      const allowed = await window.freighterApi.setAllowed();
      if (allowed && allowed.error) throw new Error(allowed.error);
      const addrObj = await window.freighterApi.getAddress();
      const pubkey = typeof addrObj === "string" ? addrObj : (addrObj && addrObj.address) || "";
      if (!pubkey) throw new Error("No public key returned");
      state.walletPublicKey = pubkey;
      state.mode = "testnet";
      label.textContent = "Freighter: " + shortAddr(pubkey);
      btn.textContent = shortAddr(pubkey);
      document.getElementById("horizon-pubkey-input").value = pubkey;
      render();
    } catch (err) {
      label.textContent = "Freighter connection cancelled (" + (err && err.message ? err.message : "denied") + ")";
    }
  }

  function wireEvents() {
    document.getElementById("invoice-hash").value = randomHex64();

    // Runtime mode pills
    document.getElementById("mode-sandbox-btn").addEventListener("click", function () {
      state.mode = "sandbox";
      document.getElementById("runtime-text").textContent =
        "LOCAL POLICY SIMULATOR — Seven policy gates, two-decimal amounts. No transactions are signed or submitted.";
      render();
    });
    document.getElementById("mode-testnet-btn").addEventListener("click", function () {
      state.mode = "testnet";
      document.getElementById("runtime-text").textContent =
        "TESTNET INSPECTOR — Read-only Horizon and Soroban RPC queries. All vault actions remain local simulations.";
      pingLatestLedger();
      render();
    });

    document.getElementById("connect-wallet-btn").addEventListener("click", connectFreighter);
    document.getElementById("fetch-ledger-btn").addEventListener("click", pingLatestLedger);
    document.getElementById("fetch-account-btn").addEventListener("click", inspectAccount);
    document.getElementById("query-contract-events-btn").addEventListener("click", queryContractEvents);

    // Reset
    document.getElementById("hero-reset-btn").addEventListener("click", function () {
      state = makeInitialState();
      document.getElementById("invoice-hash").value = randomHex64();
      setReadout("READY", false, "Sandbox reset to genesis ledger 1,000.\nBoth isolated agent vaults are active and funded.");
      render();
    });

    // Agent vault tabs
    document.querySelectorAll(".agent-tab").forEach(function (tab) {
      tab.addEventListener("click", function () {
        state.activeAgent = tab.getAttribute("data-agent");
        render();
      });
    });

    // Slider previews
    document.getElementById("max-tx-range").addEventListener("input", function (e) {
      const v = activeVault();
      document.getElementById("max-tx-val").textContent = fmt(e.target.value) + " " + v.token;
    });
    document.getElementById("daily-limit-range").addEventListener("input", function (e) {
      const v = activeVault();
      document.getElementById("daily-limit-val").textContent = fmt(e.target.value) + " " + v.token;
    });
    document.getElementById("expiry-range").addEventListener("input", function (e) {
      const days = Number(e.target.value);
      const target = state.ledger + days * DAY_LEDGERS;
      document.getElementById("expiry-val").textContent =
        "+" + days + "d (" + target.toLocaleString("en-US") + ")";
    });

    // Apply policy
    document.getElementById("apply-policy-btn").addEventListener("click", function () {
      const v = activeVault();
      const maxTx = Number(document.getElementById("max-tx-range").value);
      const daily = Number(document.getElementById("daily-limit-range").value);
      const days = Number(document.getElementById("expiry-range").value);
      if (maxTx > daily) {
        setReadout("INVALID POLICY", true, "Error::InvalidPolicy\nmax_per_tx (" + fmt(maxTx) + ") cannot exceed daily_limit (" + fmt(daily) + ").");
        return;
      }
      v.maxPerTx = maxTx;
      v.dailyLimit = daily;
      v.expiryLedger = state.ledger + days * DAY_LEDGERS;
      state.ledger += 1;
      pushEvent({
        ledger: state.ledger,
        type: "PolicyUpdated",
        category: "ADMIN",
        agent: v.key,
        recipient: "-",
        amount: "-",
        outcome: "max " + fmt(maxTx) + " / day " + fmt(daily),
        hash: "-"
      });
      setReadout("POLICY UPDATED", false, "update_policy() committed at ledger " + state.ledger + ".\nNew rails: max_per_tx = " + fmt(maxTx) + ", daily_limit = " + fmt(daily) + ".");
      render();
    });

    // Advance +1 ledger day
    document.getElementById("advance-day-btn").addEventListener("click", function () {
      state.ledger += DAY_LEDGERS;
      setReadout("LEDGER ADVANCED", false, "Ledger advanced +17,280 blocks (~24h) to #" + state.ledger.toLocaleString("en-US") + ".\nEffective spend in the new fixed window is 0.00.");
      render();
    });

    // Jump past expiry
    document.getElementById("expire-vault-btn").addEventListener("click", function () {
      const v = activeVault();
      state.ledger = Math.max(state.ledger, v.expiryLedger);
      setReadout("VAULT EXPIRED", true, "Ledger #" + state.ledger.toLocaleString("en-US") + " (>= expiry_ledger).\nAgent payouts are blocked. Owner withdraw() remains open.");
      render();
    });

    // Add recipient
    document.getElementById("add-recipient-btn").addEventListener("click", function () {
      const v = activeVault();
      const rawAddr = document.getElementById("custom-recipient-addr").value.trim().toUpperCase();
      const rawLabel = document.getElementById("custom-recipient-label").value.trim() || "Approved API";
      if (!/^[GC][A-Z2-7]{55}$/.test(rawAddr)) {
        setReadout("INVALID ADDRESS", true, "Provide a valid 56-character Stellar G... or C... Base32 StrKey address (A-Z, 2-7).");
        return;
      }
      if (isAllowedRecipient(v, rawAddr)) {
        setReadout("ALREADY ALLOWED", false, shortAddr(rawAddr) + " is already on this vault's allowlist.");
        return;
      }
      if (v.allowlist.length >= MAX_ALLOWLIST_LEN) {
        setReadout("ALLOWLIST FULL", true, "Error::AllowlistFull — maximum 32 recipients per vault.");
        return;
      }
      v.allowlist.push({ label: rawLabel, addr: rawAddr });
      document.getElementById("custom-recipient-addr").value = "";
      document.getElementById("custom-recipient-label").value = "";
      state.ledger += 1;
      pushEvent({
        ledger: state.ledger,
        type: "RecipientAdded",
        category: "ADMIN",
        agent: v.key,
        recipient: rawLabel,
        amount: "-",
        outcome: "allowlisted",
        hash: "-"
      });
      render();
    });

    // Deposit / Withdraw / Freeze
    document.getElementById("deposit-btn").addEventListener("click", function () {
      const v = activeVault();
      v.balance = Number((v.balance + 50).toFixed(2));
      if (v.balance > v.initialBalance) v.initialBalance = v.balance;
      state.ledger += 1;
      pushEvent({
        ledger: state.ledger,
        type: "VaultDeposited",
        category: "ADMIN",
        agent: v.key,
        recipient: "Escrow Vault",
        amount: "+50.00 " + v.token,
        outcome: "balance " + fmt(v.balance),
        hash: "-"
      });
      setReadout("DEPOSITED", false, "deposit() added 50.00 " + v.token + " to " + v.name + " escrow.");
      render();
    });

    document.getElementById("withdraw-btn").addEventListener("click", function () {
      const v = activeVault();
      if (v.balance <= 0) {
        setReadout("EMPTY VAULT", true, "Error::InsufficientBalance — vault balance is already 0.00.");
        return;
      }
      const amt = v.balance;
      v.balance = 0;
      state.ledger += 1;
      pushEvent({
        ledger: state.ledger,
        type: "VaultWithdrawn",
        category: "ADMIN",
        agent: v.key,
        recipient: shortAddr(OWNER_ADDR),
        amount: fmt(amt) + " " + v.token,
        outcome: "reclaimed by owner",
        hash: "-"
      });
      setReadout("RECLAIMED", false, "withdraw() returned " + fmt(amt) + " " + v.token + " directly to owner custody.");
      render();
    });

    document.getElementById("freeze-btn").addEventListener("click", function () {
      const v = activeVault();
      v.frozen = !v.frozen;
      state.ledger += 1;
      pushEvent({
        ledger: state.ledger,
        type: "VaultFrozen",
        category: "ADMIN",
        agent: v.key,
        recipient: "-",
        amount: "-",
        outcome: v.frozen ? "frozen = true" : "frozen = false",
        hash: "-"
      });
      setReadout(
        v.frozen ? "VAULT FROZEN" : "VAULT ACTIVE",
        v.frozen,
        v.frozen
          ? "Agent payments are blocked with reason VaultFrozen. No tokens move."
          : "Vault unfrozen by owner. Agent payments resume under enforced policy rails."
      );
      render();
    });

    // Invoice form helpers
    document.getElementById("contract-fn-select").addEventListener("change", render);
    document.getElementById("gen-hash-btn").addEventListener("click", function () {
      document.getElementById("invoice-hash").value = randomHex64();
    });
    document.getElementById("reuse-hash-btn").addEventListener("click", function () {
      if (state.lastInvoiceHash) {
        document.getElementById("invoice-hash").value = state.lastInvoiceHash;
      }
    });
    document.getElementById("invoice-form").addEventListener("submit", function (e) {
      e.preventDefault();
      executeInvoice(
        document.getElementById("invoice-recipient").value,
        document.getElementById("invoice-amount").value,
        document.getElementById("invoice-hash").value,
        document.getElementById("contract-fn-select").value
      );
    });

    // 10-Second Drills
    document.getElementById("scen-valid").addEventListener("click", function () {
      const v = activeVault();
      const target = v.allowlist[0] ? v.allowlist[0].addr : ROGUE_VENDOR.addr;
      const amt = Math.min(12, v.maxPerTx);
      const hash = randomHex64();
      document.getElementById("invoice-recipient").value = target;
      document.getElementById("invoice-amount").value = fmt(amt);
      document.getElementById("invoice-hash").value = hash;
      executeInvoice(target, amt, hash, document.getElementById("contract-fn-select").value);
    });

    document.getElementById("scen-pertx").addEventListener("click", function () {
      const v = activeVault();
      const target = v.allowlist[0] ? v.allowlist[0].addr : ROGUE_VENDOR.addr;
      const amt = Number((v.maxPerTx + 7).toFixed(2));
      const hash = randomHex64();
      document.getElementById("invoice-recipient").value = target;
      document.getElementById("invoice-amount").value = fmt(amt);
      document.getElementById("invoice-hash").value = hash;
      executeInvoice(target, amt, hash, document.getElementById("contract-fn-select").value);
    });

    document.getElementById("scen-rogue").addEventListener("click", function () {
      const hash = randomHex64();
      document.getElementById("invoice-recipient").value = ROGUE_VENDOR.addr;
      document.getElementById("invoice-amount").value = "8.00";
      document.getElementById("invoice-hash").value = hash;
      executeInvoice(ROGUE_VENDOR.addr, 8, hash, document.getElementById("contract-fn-select").value);
    });

    document.getElementById("scen-replay").addEventListener("click", function () {
      const v = activeVault();
      const target = v.allowlist[0] ? v.allowlist[0].addr : ROGUE_VENDOR.addr;
      const entrypoint = document.getElementById("contract-fn-select").value;
      let existingHash = null;
      v.usedInvoices.forEach(function (h) { existingHash = h; });
      if (!existingHash) {
        existingHash = randomHex64();
        if (!executeInvoice(target, Math.min(5, v.maxPerTx), existingHash, entrypoint)) return;
      }
      document.getElementById("invoice-recipient").value = target;
      document.getElementById("invoice-amount").value = "5.00";
      document.getElementById("invoice-hash").value = existingHash;
      executeInvoice(target, 5, existingHash, entrypoint);
    });

    document.getElementById("scen-daily").addEventListener("click", function () {
      const v = activeVault();
      const target = v.allowlist[0] ? v.allowlist[0].addr : ROGUE_VENDOR.addr;
      const entrypoint = document.getElementById("contract-fn-select").value;
      let remaining = hundredths(v.dailyLimit) - hundredths(effectiveDailySpent(v));
      // Keep this a bounded drill. Avoid ending on a successful payment labeled BLOCK.
      const steps = Math.floor(remaining / hundredths(v.maxPerTx));
      if (steps > 12 || steps * v.maxPerTx > v.balance) {
        setReadout("DRILL UNAVAILABLE", false, "This drill needs enough balance to approach the daily limit in at most 12 setup payments. Adjust the caps or fund the sandbox vault.");
        return;
      }
      for (let i = 0; i < steps; i++) {
        if (!executeInvoice(target, v.maxPerTx, randomHex64(), entrypoint)) return;
        remaining = hundredths(v.dailyLimit) - hundredths(effectiveDailySpent(v));
      }
      const attemptAmt = Math.min(v.maxPerTx, Math.max(1, (remaining + 100) / 100));
      const hash = randomHex64();
      document.getElementById("invoice-recipient").value = target;
      document.getElementById("invoice-amount").value = fmt(attemptAmt);
      document.getElementById("invoice-hash").value = hash;
      executeInvoice(target, attemptAmt, hash, entrypoint);
    });

    document.getElementById("scen-freeze-test").addEventListener("click", function () {
      const v = activeVault();
      if (!v.frozen) {
        v.frozen = true;
        state.ledger += 1;
        pushEvent({
          ledger: state.ledger,
          type: "VaultFrozen",
          category: "ADMIN",
          agent: v.key,
          recipient: "-",
          amount: "-",
          outcome: "frozen = true",
          hash: "-"
        });
      }
      const target = v.allowlist[0] ? v.allowlist[0].addr : ROGUE_VENDOR.addr;
      const hash = randomHex64();
      document.getElementById("invoice-recipient").value = target;
      document.getElementById("invoice-amount").value = "10.00";
      document.getElementById("invoice-hash").value = hash;
      executeInvoice(target, 10, hash, document.getElementById("contract-fn-select").value);
    });

    // Event filters
    document.querySelectorAll(".filter-pill").forEach(function (btn) {
      btn.addEventListener("click", function () {
        state.filter = btn.getAttribute("data-filter");
        document.querySelectorAll(".filter-pill").forEach(function (b) {
          b.classList.toggle("is-active", b === btn);
        });
        render();
      });
    });

    // Export JSON log
    document.getElementById("export-log-btn").addEventListener("click", function () {
      const blob = new Blob([JSON.stringify(state.events, null, 2)], { type: "application/json" });
      const url = URL.createObjectURL(blob);
      const a = document.createElement("a");
      a.href = url;
      a.download = "orbit402-events-ledger-" + state.ledger + ".json";
      document.body.appendChild(a);
      a.click();
      document.body.removeChild(a);
      URL.revokeObjectURL(url);
    });

    // Copy deploy command
    document.getElementById("copy-deploy-btn").addEventListener("click", function () {
      const cmd = document.getElementById("deploy-cmd").textContent.trim();
      const btn = document.getElementById("copy-deploy-btn");
      if (navigator.clipboard && navigator.clipboard.writeText) {
        navigator.clipboard.writeText(cmd).then(function () {
          btn.textContent = "Copied";
          window.setTimeout(function () { btn.textContent = "Copy Command"; }, 1800);
        }).catch(function () {
          btn.textContent = "Select & Copy";
        });
      }
    });
  }

  // Node can exercise the same policy functions without a DOM or a second implementation.
  if (typeof document === "undefined" && typeof module !== "undefined") {
    module.exports = { evaluatePolicy, parseInvoiceAmount };
    return;
  }

  document.addEventListener("DOMContentLoaded", function () {
    initStarfield();
    wireEvents();
    render();
  });
})();
