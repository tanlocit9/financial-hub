# Ready-to-use Codex prompts for Financial Hub

Use [the goal plan](../plans/frontend-fire-roadmap.md). Copy the common rules and one goal prompt into a fresh Codex session. Run only the chosen goal; do not implement all goals at once. Replace placeholders only with non-sensitive project context. These prompts are implementation briefs, not gateway job payloads.

## Common prefix (copy with every goal)

```text
Work in the Financial Hub repository. Read applicable AGENTS.md, README, the current code/tests and docs/plans/frontend-fire-roadmap.md. Implement only the selected goal. Inspect actual baseline first; distinguish existing code from proposed features. Preserve data, existing CLI, SQLite and rollback paths. Keep business logic in Rust; React is a UI, not a second ledger.

Before edits, produce a scoped plan: deliverable, likely files/components, dependencies, acceptance and verification. If the installed Omni agent-runner skill is available, follow its instructions to estimate and split independent text jobs (contract/architecture, UI, test design, privacy review as useful). Gateway jobs must use sanitized minimum context and synthetic fixtures. Do not send anything until the required dry-run and explicit approval of prompt, endpoint and model routes. If the skill or its configuration is absent, report it and continue local planning; do not fabricate or silently configure credentials. Workers return text only; Codex owns actual edits, tests and integration.

No real financial data, credentials, PDF, bank details or private exports in source, prompts, logs, fixtures or public static/cache assets. Do not start live imports, OAuth, public deployment, broker trading or real-account cutover. Do not merge or publish without authorization. Preserve unrelated behavior and keep diffs focused.

Run applicable cargo fmt --check, cargo check, cargo test, frontend build/typecheck/lint/tests and git diff --check. Report actual test output, limitations, changed files, acceptance status and rollback notes. Stop at this goal; do not proceed to the next until review.
```

## G0 — Migration foundation

```text
Goal G0: establish a migration-first React + TypeScript + Vite frontend without rewriting the Rust backend. Inspect src/ui, route registration, data-dir, existing tests, OAuth callbacks and CLI. Inventory parity and API candidates, choose the smallest reusable frontend structure and dependency set, propose typed API/error contracts, same-origin/auth/CSRF boundaries and rollback. Implement a minimal shell with navigation and synthetic data; preserve existing HTML routes and CLI. Add build/test scripts and README instructions. Verify mobile widths (360/390/412px), desktop, keyboard and zoom where a browser is available; report missing browser verification honestly. No new financial domain or actual account access.
```

## G1 — Banking parity

```text
Goal G1: port the verified Banking capabilities to the new frontend. Confirm G0 gate and read current route/feature inventory; map existing statement/account, sync, review, tags, payment, Calendar and relevant import flows to reusable API-backed UI. Reuse current backend domain logic; do not duplicate parsing, reconciliation, reminder or payment rules. Preserve data-dir/CLI and HTML rollback. Test loading/empty/error states, retries/idempotency, due-date edits, partial/full payment and permissions with synthetic fixtures. Demonstrate feature parity against actual implemented baseline and list any not-yet-implemented or live-account-only checks. Do not trigger real account actions.
```

## G2 — Liabilities & assets

```text
Goal G2: implement independent asset and liability registries with stable IDs, integer VND amounts, local business dates, history/as-of, and audited reconciliation. Inspect existing credit card/loan/installment tables and avoid a duplicate debt ledger. Distinguish limit, principal, interest/fee, payment due and current balance; support payment schedule and liquidity categorization with unknown data explicitly labeled. Add migration/stable contract, API, responsive UI and unit/integration fixtures for repayments, snapshots and duplicate imports. Show how balances reconcile and document any unresolved debt modeling choice; no real data migration.
```

## G3 — Portfolio & cash flow

```text
Goal G3: build a transaction ledger and cash flow boundary using approved G2 identities. Support buy/sell, fees, tax, cash transfers, contributions/withdrawals, income/expenses, dividends and settlement where applicable. Document cost basis and return methodology (TWR/MWR or another justified method), distinguish realized from unrealized P&L, external flows from returns and settled cash from pending cash. Add tests for losses, partial exits, deposits, duplicate imports, internal transfer and fee/tax reconciliation. No broker API or orders, no hardcoded personal positions; report migration and reconciliation gates.
```

## G4 — Financial overview

```text
Goal G4: create an API-backed financial dashboard: gross assets, liabilities, net worth, eligible liquid assets, monthly net cash flow, net investment returns and historic trends. Use authoritative G2/G3 sources with consistent asOf/revision. Add drill-down to relevant detail, accessible charts with text equivalents, mobile/desktop responsive layout, zoom and explicit missing/stale/error/empty states. Do not invent totals, count transfers twice or duplicate the ledger in frontend. Use synthetic fixtures to verify each metric against source data and test frontend interactions.
```

## G5 — FIRE projection

```text
Goal G5: implement a deterministic projection engine in Rust and React visualization. Inputs: eligible investable assets, liabilities and repayment schedules, monthly income/expenses/contributions, historical after-cost returns, configurable future scenarios, inflation, withdrawal rate and forecast horizon. Calculate monthly asset/debt/cash-flow trajectory without double-counting principal or debt; model freed cash flow when debt ends. Keep nominal/real units consistent. Target = monthly expenses × 12 / withdrawal rate; show inflation-adjusted target curve, projected asset curves, first crossing or no crossing, assumptions and milestones. Historical return is not a forecast. Use synthetic fixtures for payoff, zero return, negative cash flow, inflation, no crossing and invalid/missing input. Compare several monthly steps to hand calculations. No fixed personal goals or implied guaranteed date.
```

## G6 — Integration & hardening

```text
Goal G6: prepare private Personal Hub navigation and read-only financial summary plus explicitly authorized Omni market/portfolio adapters. Review prior gates and versioned API contracts; implement least privilege, auth/revoke, asOf/revision, freshness, timeouts and offline/stale states; do not share DB, bank statements, debt or credentials with Omni. Keep app usable standalone and avoid startup dependency cycles. Test permissions, export/backup/rollback, failure paths, contract compatibility and public bundle/cache/log isolation. No production deployment, real-account cutover or public data unless separately approved.
```

## Optional Agent Runner job template

Use the installed skill's current input format and validation, not a shell command guessed from this document. Example bounded job (synthetic context only):

```json
[
  {
    "role": "contract",
    "prompt": "Review the supplied sanitized API contract and goal acceptance criteria. Identify concrete compatibility risks and missing edge cases. Do not implement or request secrets.",
    "systemPrompt": "Return concise findings, evidence, uncertainty and testable recommendations."
  },
  {
    "role": "tests",
    "prompt": "From the supplied synthetic fixtures and same goal acceptance criteria, propose deterministic tests and expected outcomes."
  }
]
```

Use dry-run first. Send to gateway only after approval required by the skill. Codex must independently verify every result; workers cannot edit the repo or execute tests.
