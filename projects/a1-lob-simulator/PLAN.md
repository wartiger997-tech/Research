# Project A1 — Plan

## Guardrails (from `Agent.md`)
- [x] Shallow clone upstream into git-ignored `.upstream_cache/` (`--depth 1`).
- [x] Blueprint first (`REVERSE_ENGINEERING.md`), then clean-room code in `projects/a1-lob-simulator/src/`.
- [x] No upstream copy-paste; only algorithms/data structures re-implemented.
- [x] Backtest/paper only; no live routing, no secrets.
- [x] Zero-allocation, lock-free hot tick path; deterministic replay.
- [x] `cargo check` + `cargo test` must pass with no warnings.

## Steps
1. [x] Read `Agent.md`, clone `nkaz001/hftbacktest` shallow.
2. [x] Trace L2/L3 depth, latency, queue/FIFO fill, fee, event loop.
3. [x] Write `REVERSE_ENGINEERING.md`.
4. [x] Build `a1-lob-simulator` crate:
   - `types.rs` (Side/Order/Tick/OrderAction/Status)
   - `depth.rs` (fixed-array L2 book, BBO/snapshot, zero-alloc)
   - `latency.rs` (constant + interpolated latency, preallocated order/action rings)
   - `queue.rs` (FIFO queue-position + L3 order-level FIFO)
   - `fees.rs` (value/quantity/flat/directional), `risk.rs` (position/id/kill-switch)
   - `exchange.rs` (L2/L3, TIF, market/cancel/modify, partial fills)
   - `replay.rs`, `sample.rs` (L2+L3), `data.rs` (CSV)
   - `bin/bench.rs` (naive mid vs queue-aware + 5 ms, `--mode l2|l3`)
5. [x] `cargo test` (45 passed), clippy `-D warnings`, fmt clean, L2/L3 benches, replay CLI,
   Python ctypes example.
6. [ ] Clean up `.upstream_cache/` (or remind user).