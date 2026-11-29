# Pi Agent Rules — Reverse-Engineering & Quant/HFT Showcase Builds

## 1. Strict Model & Cost Guardrails
- Use ONLY free models configured in `~/.pi/agent/models.json` by default. Never switch arbitrarily to paid models.
- Only one paid model is permitted if ever needed: `deepseek/deepseek-v4-flash` (DeepSeek V4 Flash — input: 0.0453, output: 0.136, cacheRead: 0.0045, cacheWrite: 0).
- MANDATORY CONFIRMATION GATE: Before switching to `deepseek/deepseek-v4-flash`, STOP and ask for explicit user confirmation stating why free models failed, which files will be processed, and the exact cost rates.

## 2. Reverse-Engineering & Clean-Room Build Rules
- Clone upstream repositories into `./.upstream_cache/` (git-ignored) using `git clone --depth 1` to save disk space in Codespaces.
- Never copy-paste entire upstream repos into `./src/`. Instead, read and trace the core algorithms, data structures, state machines, and interfaces, write a detailed `REVERSE_ENGINEERING.md` blueprint, and implement a clean, modular, standalone showcase version in `./src/` with unit tests and realistic fee/latency simulation.
- Default all execution modes to `backtest` or `paper`—never enable real-money live order routing without explicit `.env` flags and kill-switches.


# Low-Latency Rust Microstructure Rules
- Avoid heap allocations, locks, and blocking I/O on the hot tick-processing path.
- Benchmark tick-to-signal latency in microseconds and verify deterministic replay behavior.
- Run `cargo check` and `cargo test` after code changes and resolve all compiler warnings.


# Global Pi Agent Guardrails — Quant, Trading & HFT Showcase Projects

## 1. Strict Model Selection & Paid Confirmation Gate
- **Free Models Default:** Use ONLY verified free models configured in `~/.pi/agent/models.json` by default. Never switch arbitrarily to any paid model.
- **Single Approved Paid Model:** No paid model is allowed EXCEPT:
  - Model ID: `deepseek/deepseek-v4-flash`
  - Display Name: `DeepSeek V4 Flash (Cheapest / DeepSeek)`
  - Capabilities: `reasoning: true`, `input: ["text"]`
  - Cost Reference: `input: 0.0453`, `output: 0.136`, `cacheRead: 0.0045`, `cacheWrite: 0`
- **Mandatory User Confirmation Before Paid Switch:** Before switching to `deepseek/deepseek-v4-flash` (or configuring code to call it), STOP and ask the user for explicit confirmation first. Show:
  1. Why the free model cannot complete the current step.
  2. Which exact task/files will run on `deepseek/deepseek-v4-flash`.
  3. The exact model ID (`deepseek/deepseek-v4-flash`) and cost rates (`input: 0.0453`, `output: 0.136`, `cacheRead: 0.0045`, `cacheWrite: 0`).
  - Wait for explicit user confirmation before proceeding.

## 2. Reverse-Engineering & Clean-Room Engineering Rules
- **Shallow Clones Only:** Clone upstream reference repos into `./.upstream_cache/` (added to `.gitignore`) using `git clone --depth 1` to conserve disk space.
- **Blueprint First, Code Second:** Never copy-paste entire upstream repositories into `./src/`. First inspect the core logic and write `REVERSE_ENGINEERING.md` documenting algorithms, data structures, and interfaces; then build a clean, standalone implementation with unit tests.
- **Keep Upstream Cache Disposable:** Remind the user or clean up `./.upstream_cache/` once reverse-engineering is complete so Codespace storage stays minimal.

## 3. Financial & Execution Safety Rules
- **Zero Look-Ahead Bias:** Strictly prevent future data leakage in feature engineering, labels, scaling, and backtest fills. Always include realistic maker/taker fees and slippage.
- **Paper-First Execution Lock:** Default all trading engines to `backtest` or `paper` mode. Never enable real-money `live` order placement unless `EXECUTION_MODE=live` and `ALLOW_LIVE_TRADING=true` are explicitly set in `.env` and startup safety checks pass.
- **Mandatory Risk Guardrails:** Every execution module must enforce max position sizing, idempotent `client_order_id` generation, SQLite/disk state persistence, startup exchange reconciliation, and a hard daily drawdown kill-switch.
- **No Hardcoded Secrets:** Load all API keys and secrets strictly from `.env` (never commit `.env` or print credentials in logs).