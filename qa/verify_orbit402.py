r"""Headless Playwright verification for Orbit402 web console.

Checks:
- Zero console errors, zero page errors, zero CSP violations
- Zero external HTTP requests on initial load (100% local zero-CDN bundle)
- Zero colored Emoji (\p{Extended_Pictographic}) and zero forbidden mint hex
- Zero horizontal overflow at 1440x900 and 375x812
- Interactive drills: Valid Allow, Over Per-Tx Block, Rogue Block, Replay Block,
  Daily Cap Block, Day Rollover (+17,280 ledgers), Freeze Kill-Switch, Event Filters
- Minimum invoice amount, strict event semantics and shared ledger across vaults
- Captures qa/orbit402_1440.jpg and qa/orbit402_375.jpg
"""

import functools
import http.server
import re
import socketserver
import threading
from pathlib import Path
from playwright.sync_api import sync_playwright

ROOT = Path(__file__).resolve().parent.parent
WEB_DIR = ROOT / "web"
QA_DIR = ROOT / "qa"


class QuietHandler(http.server.SimpleHTTPRequestHandler):
    def log_message(self, fmt, *args):  # noqa: A002
        pass


def start_server():
    handler = functools.partial(QuietHandler, directory=str(WEB_DIR))
    httpd = socketserver.TCPServer(("127.0.0.1", 0), handler)
    port = httpd.server_address[1]
    thread = threading.Thread(target=httpd.serve_forever, daemon=True)
    thread.start()
    return httpd, port


def static_audit():
    # Reject #68E8D4 and common emoji Unicode blocks across web/
    emoji_re = re.compile(
        "["
        "\U0001F300-\U0001FAFF"
        "\U00002600-\U000027BF"
        "\U0001F1E6-\U0001F1FF"
        "]"
    )
    hits = []
    for p in WEB_DIR.iterdir():
        if p.suffix.lower() in {".html", ".css", ".js"}:
            txt = p.read_text(encoding="utf-8")
            if "#68e8d4" in txt.lower():
                hits.append(f"Forbidden mint hex #68E8D4 in {p.name}")
            m = emoji_re.search(txt)
            if m:
                hits.append(f"Emoji character {repr(m.group(0))} in {p.name}")
    assert not hits, f"Static audit failed: {hits}"
    print("[PASS] Static audit: 0 emoji, 0 #68E8D4 across web/")


def verify_invoice_boundaries(page):
    page.click("#hero-reset-btn")
    page.select_option("#contract-fn-select", "pay_invoice_strict")
    rows = page.locator("#event-tbody tr")
    balances = page.locator("#kpi-balance, #kpi-daily, #kpi-replays")
    before = balances.all_inner_texts()
    event_count = rows.count()

    # A fractional cent cannot settle as a zero-value payment or lock a hash.
    page.fill("#invoice-amount", "0.001")
    page.click("#invoice-form button[type=submit]")
    assert page.locator("#readout-status").inner_text() == "INVALID INPUT"
    assert rows.count() == event_count, "Sub-cent input emitted an event"
    assert balances.all_inner_texts() == before, "Sub-cent input changed vault state"

    page.fill("#invoice-amount", "0.01")
    page.click("#invoice-form button[type=submit]")
    assert rows.count() == event_count + 1
    assert "PaymentExecuted" in rows.first.inner_text()
    assert "Remaining balance 199.99 USDC" in page.locator("#readout-code").inner_text()
    assert page.locator("#kpi-balance").inner_text().startswith("199.99 ")
    assert page.locator("#kpi-daily").inner_text().startswith("0.01 ")
    assert page.locator("#kpi-replays").inner_text() == "1"

    settled = balances.all_inner_texts()
    page.click("#scen-pertx")
    assert "ExceedsPerTxLimit" in page.locator("#readout-status").inner_text()
    assert "SOROBAN TX REVERTED" in page.locator("#readout-code").inner_text()
    assert rows.count() == event_count + 1, "Strict denial emitted an event"
    assert balances.all_inner_texts() == settled, "Strict denial changed vault state"

    # A stopped drill must not keep creating rejected setup payments.
    page.click("#freeze-btn")
    count = rows.count()
    page.click("#scen-daily")
    assert "VaultFrozen" in page.locator("#readout-status").inner_text()
    assert page.locator("#kpi-blocked").inner_text() == "2"
    assert rows.count() == count
    assert balances.all_inner_texts() == settled

    # A low per-payment cap would otherwise make the drill stop at a success.
    page.click("#hero-reset-btn")
    page.locator("#max-tx-range").press("Home")
    page.click("#apply-policy-btn")
    before = balances.all_inner_texts()
    count = rows.count()
    page.click("#scen-daily")
    assert page.locator("#readout-status").inner_text() == "DRILL UNAVAILABLE"
    assert rows.count() == count
    assert balances.all_inner_texts() == before


def verify_shared_ledger(page):
    page.click("#hero-reset-btn")
    badge = page.locator("#vault-badge")
    ledger = page.locator("#kpi-ledger")
    page.click(".agent-tab[data-agent='devops']")
    page.click("#expire-vault-btn")
    assert badge.inner_text() == "EXPIRED"
    latest = ledger.inner_text()

    # Research expires earlier. Jumping to its expiry again must be a no-op.
    page.click(".agent-tab[data-agent='research']")
    assert badge.inner_text() == "EXPIRED"
    page.click("#expire-vault-btn")
    assert ledger.inner_text() == latest, "Expiry drill rewound the shared ledger"
    assert badge.inner_text() == "EXPIRED"
    page.click(".agent-tab[data-agent='devops']")
    assert badge.inner_text() == "EXPIRED"


def main():
    static_audit()
    httpd, port = start_server()
    base_url = f"http://127.0.0.1:{port}/index.html"
    console_errors = []
    page_errors = []
    external_reqs = []

    def record_external(req):
        if not req.url.startswith((f"http://127.0.0.1:{port}/", "data:", "blob:")):
            external_reqs.append(req.url)

    try:
        with sync_playwright() as p:
            browser = p.chromium.launch(headless=True)

            # Desktop 1440x900
            ctx = browser.new_context(viewport={"width": 1440, "height": 900}, device_scale_factor=2)
            page = ctx.new_page()
            page.on("console", lambda msg: console_errors.append(msg.text) if msg.type == "error" else None)
            page.on("pageerror", lambda err: page_errors.append(str(err)))
            page.on("request", record_external)

            page.goto(base_url, wait_until="networkidle")
            page.wait_for_timeout(450)

            overflow_1440 = page.evaluate("document.documentElement.scrollWidth > window.innerWidth")
            assert not overflow_1440, "Desktop 1440px horizontal overflow detected"

            # Run 10-second drills so screenshot shows real live firewall action
            page.click("#scen-valid")      # -12.00 => 188.00 left, daily 12.00
            page.click("#scen-pertx")      # blocked: ExceedsPerTxLimit
            page.click("#scen-rogue")      # blocked: RecipientNotAllowed
            page.click("#scen-replay")     # blocked: InvoiceReplay (uses existing valid hash)
            page.wait_for_timeout(300)

            kpi_bal = page.locator("#kpi-balance").inner_text()
            kpi_blk = page.locator("#kpi-blocked").inner_text()
            readout_status = page.locator("#readout-status").inner_text()
            event_rows = page.locator("#event-tbody tr").count()

            assert "188.00" in kpi_bal, f"Expected 188.00 balance, got {kpi_bal!r}"
            assert kpi_blk.strip() == "3", f"Expected 3 blocked attempts, got {kpi_blk!r}"
            assert "InvoiceReplay" in readout_status, f"Expected InvoiceReplay status, got {readout_status!r}"
            assert event_rows >= 6, f"Expected >=6 events in log, got {event_rows}"

            # Capture hero fold cleanly first (top of page showing planetary crescent + KPIs)
            page.evaluate("window.scrollTo(0, 0)")
            page.wait_for_timeout(150)
            page.screenshot(path=str(QA_DIR / "orbit402_1440_fold.jpg"), type="jpeg", quality=92, full_page=False)
            # Capture full desktop page with live firewall drills executed
            page.screenshot(path=str(QA_DIR / "orbit402_1440.jpg"), type="jpeg", quality=90, full_page=True)

            # Test Daily Cap -> Rollover -> Kill-Switch
            page.click("#scen-daily")
            assert "ExceedsDailyLimit" in page.locator("#readout-status").inner_text()
            page.click("#advance-day-btn")
            assert "0.00" in page.locator("#kpi-daily").inner_text()
            page.click("#freeze-btn")
            assert page.locator("#vault-badge").inner_text().strip() == "FROZEN"
            page.click("#scen-valid")
            assert "VaultFrozen" in page.locator("#readout-status").inner_text()

            # Test event filter & strict mode toggle
            page.click(".filter-pill[data-filter='PolicyBlocked']")
            blocked_rows = page.locator("#event-tbody tr").count()
            assert blocked_rows >= 4, f"Expected >=4 filtered blocked rows, got {blocked_rows}"

            page.select_option("#contract-fn-select", "pay_invoice_strict")
            page.click("#scen-valid")
            assert "SOROBAN TX REVERTED" in page.locator("#readout-code").inner_text()
            verify_invoice_boundaries(page)
            verify_shared_ledger(page)
            ctx.close()

            # Mobile 375x812
            ctx_m = browser.new_context(viewport={"width": 375, "height": 812}, device_scale_factor=2, is_mobile=True)
            page_m = ctx_m.new_page()
            page_m.on("console", lambda msg: console_errors.append("[mobile] " + msg.text) if msg.type == "error" else None)
            page_m.on("pageerror", lambda err: page_errors.append("[mobile] " + str(err)))
            page_m.on("request", record_external)
            page_m.goto(base_url, wait_until="networkidle")
            page_m.wait_for_timeout(400)

            overflow_375 = page_m.evaluate("document.documentElement.scrollWidth > window.innerWidth")
            assert not overflow_375, "Mobile 375px horizontal overflow detected"
            page_m.screenshot(path=str(QA_DIR / "orbit402_375.jpg"), type="jpeg", quality=90, full_page=True)
            page_m.screenshot(path=str(QA_DIR / "orbit402_375_fold.jpg"), type="jpeg", quality=90, full_page=False)
            ctx_m.close()

            browser.close()
    finally:
        httpd.shutdown()

    assert not console_errors, f"Console errors: {console_errors}"
    assert not page_errors, f"Page errors: {page_errors}"
    assert not external_reqs, f"Unexpected external requests: {external_reqs}"
    print(f"[PASS] Desktop 1440x900 & Mobile 375x812 verified: 0 console errors, 0 page errors, 0 external requests, 0 overflow")
    print(f"[PASS] Interactive drills verified: balance={kpi_bal!r}, blocked={kpi_blk!r}, events={event_rows}")
    print("[PASS] Amount precision, strict outcomes and shared ledger verified")
    print(f"[PASS] Screenshots saved in {QA_DIR}")


if __name__ == "__main__":
    main()
