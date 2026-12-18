# Financial Hub: migration-first wealth management roadmap

Status: proposed / planning only. No implementation, data migration, deployment, schedule or commitment is implied by this document.

## 1. Product goal

Financial Hub evolves from debt/statement management into the private financial domain of Personal Hub. It owns accounts, assets, liabilities, transactions, cash flow, returns, net worth and FIRE configuration. Personal Hub provides the unified frontend/navigation; Omni owns market data and research, and may read an explicitly authorized portfolio through a versioned read-only provider contract. No shared database, duplicate financial ledger or broker order execution.

## 2. Baseline and decisions

The repository currently uses Rust, Axum, SQLx and SQLite with HTML served on loopback. Verified repository documentation describes Gmail OAuth, statement email/PDF parsing, encrypted source storage, legacy import, payment tracking, tags and Calendar reminders. Treat the README as a baseline to inspect, not evidence that real-account verification has passed. Preserve the existing CLI, storage, data-dir, migrations, OAuth callback, and functional routes until parity is proven.

- Migrate frontend first, not after building more HTML UI. Proposed stack: React + TypeScript + Vite, with a reusable application shell suitable for eventual Personal Hub integration. Evaluate Tailwind, TanStack Query and ECharts; select only needed dependencies and reuse Omni UI conventions where appropriate, without importing unrelated runtime dependencies.
- Keep Rust/Axum/SQLite as the authoritative backend. Extract API contracts/domain services incrementally; serve or proxy API/UI from a controlled origin. Preserve loopback by default; no public hosting or real-account access until authentication, CSRF/session/OAuth boundaries and privacy have been reviewed.
- Start with a standalone shell that can integrate into Personal Hub without blocking local Banking. No second source of truth. Keep the existing HTML as rollback until migrated functionality passes regressions. Avoid a big-bang rewrite.

## 3. Independent goals

| Goal | Deliverable | Dependencies and acceptance |
| --- | --- | --- |
| G0 — Migration foundation | Inventory current UI, routes, data and tests; React shell, API contract/error model, synthetic screen and development/build workflow | No destructive change; same data-dir and existing CLI/UI still work; build/lint/test, smoke test, mobile/desktop and zoom; document auth/rollback |
| G1 — Banking parity | Port existing accounts/statements, sync, tags, review, payments, Calendar and relevant imports to the new UI using existing business logic | G0; parity checklist against verified baseline; retries/idempotency, error/empty/loading, existing SQL data and old UI/CLI preserved; no real-account cutover |
| G2 — Liabilities and assets | Asset registry, balance snapshots, debt principal/APR/fees, due schedule, liquidity categories, reconciliation | G0 and reviewed domain contract; separate credit limit from debt; stable IDs, VND integers, local dates, missing-data states, no double counting |
| G3 — Portfolio and cash flow | Transaction ledger, positions, cost basis, realized/unrealized P&L, fee/tax, transfers, income/expense and periodic net returns | G2 identifiers; reconciliation and idempotent imports; documented cost basis and TWR/MWR choice, fixtures for deposits/withdrawals, loss, fees and settlement |
| G4 — Financial overview | Net worth, total assets and debt, liquid assets, net monthly cash flow, returns and historical chart with drill-down | G2/G3; compare against underlying source and same as-of/revision; missing/stale data visible, not zero; responsive and accessible |
| G5 — FIRE projection | Deterministic monthly projection engine and chart; scenario controls with editable assumptions and milestone crossings | G2/G3/G4; verified cash-flow and debt inputs; historical-versus-future returns distinguished; tests for payoff, negative cash flow, zero return, inflation and no crossing; no guaranteed ETA |
| G6 — Integration and hardening | Private Personal Hub summary, authorized Omni read-only adapter, authentication and contract tests, export/backup/rollback | Prior gates; offline/stale/freshness handling, no duplicated ledger, no secrets or private data in logs, bundles or caches |

Order: G0 then G1; G2/G3 design may be reviewed in parallel after G0, but shared identifiers must be stable before integration. G4/G5 consume validated data; G6 follows. Legacy Banking milestones remain valid; do not redo completed backend work. Each goal is reviewable and may be paused independently.

## 4. Dashboard and financial model

- Net worth = assets minus liabilities at a consistent as-of time. Distinguish gross assets, net worth and FIRE-eligible net investable assets, excluding configured non-FIRE assets and reserve buckets without counting or subtracting them twice.
- Debt view: principal, rates, actual interest/fees, installment/repayment schedule and upcoming due amounts. Internal transfers are not income/expense. A repayment moves cash and principal; interest is an expense, not principal reduction.
- Portfolio view: append or correct ledger entries with auditability. Reconcile settlement and available cash; separate contributions from investment performance; include losses, fees and taxes; label return method (time-weighted or money-weighted as use case warrants), period, currency, source and missing history. Avoid annualizing one short trade into a long-term forecast.
- FIRE target = monthly spending × 12 / withdrawal rate. Spending, withdrawal rate, inflation, eligible assets, monthly contribution and forecast assumptions are configurable; portfolio returns are not withdrawal rates. Use synthetic test/config values only in the public repo.
- FIRE projection: monthly sequence models eligible assets, debts, repayment schedules, cash flow and scenario investment returns. Principal payment reduces cash and debt exactly once; if starting from net eligible assets, do not subtract the same debt twice. When debt ends, recompute cash available for contributions. Inflate the target in nominal projections or consistently use real values; do not mix bases. Historical after-cost return is evidence, not a forecast. Support conservative/base/optimistic assumptions; show projected asset and target curves, first crossing or no crossing within horizon, milestones, coverage, data freshness and inputs. Explicit uncertainty and missing-input states; no guaranteed FIRE date.

## 5. Workflow and privacy

Each goal has a bounded scope, dependency, acceptance criteria, change list and verification evidence. Use Codex's Omni [agent-runner skill](https://github.com/tanlocit9/omni/blob/main/.agents/skills/agent-runner/SKILL.md) for local estimates and independent scoped text jobs, not as an application runtime dependency. Review the installed skill and repo instructions; if absent, do not silently install or run external tooling. Follow gateway dry-run and exact prompt/endpoint/model approval requirements. Workers provide text; Codex owns repo edits, verification and integration. Do not send real balances, statements, tokens, full diffs or private data to external models. Use minimal sanitized excerpts and synthetic fixtures.

See [ready-to-use goal prompts](../prompts/goal-prompts.md). The prompts are not authorization to deploy, publish real data, send gateway prompts, run live imports or merge a PR. Review one goal at a time; verify `cargo fmt --check`, `cargo check`, `cargo test`, `git diff --check` and frontend checks introduced by G0 (build/typecheck/lint/tests as available). Document actual results and blockers, never claim unexecuted checks passed.
