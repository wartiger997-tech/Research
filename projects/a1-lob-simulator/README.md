# Project A1 — Zero-Allocation LOB & Tick Replay Simulator

A standalone, deterministic Rust library that re-implements the core of
[`nkaz001/hftbacktest`](https://github.com/nkaz001/hftbacktest) in a clean-room fashion:

* **Level-2 order book** — fixed-array price ladders, O(1) updates, no allocation on the hot path.
* **L1/BBO, snapshot and clear** handling.
* **Latency queue** — constant or historically interpolated order-entry / order-response latency
  with preallocated order and action ring buffers.
* **FIFO fill simulator** — queue-position depletion with partial fills, plus order-level
  price-time FIFO for L3 market-by-order feeds.
* **Order lifecycle** — limit and market orders, GTC / IOC / FOK / GTX time-in-force, cancel and
  modify (with queue reset on price change or size increase).
* **Fee models** — value, quantity, flat-per-trade and directional (buyer/seller) fees.
* **Risk guardrails** — max position, max order size, idempotent client order ids, and a daily
  drawdown kill switch.
* **Deterministic replay** — discrete-event loop over exchange feed, local feed, and order/action
  buses.
* **Data** — deterministic synthetic L2/L3 tick generators and a CSV loader.
* **Bindings** — C ABI (`cdylib`) + dependency-free Python `ctypes` wrapper.
* **Benchmarks** — criterion micro-benchmarks plus a naive-mid vs queue-aware comparison in L2/L3
  mode.

> Backtest / paper only. There is no live order routing, no network I/O, and no secrets.

## Layout

```
projects/a1-lob-simulator/
├── Cargo.toml
├── PLAN.md
├── REVERSE_ENGINEERING.md
├── README.md
├── LICENSE
├── rustfmt.toml
├── .github/workflows/ci.yml
├── benches/tick_bench.rs
├── python/
│   ├── a1lob.py
│   ├── example.py
│   └── README.md
└── src/
    ├── lib.rs                  # crate root / re-exports
    ├── types.rs                # Side, Order, Tick, OrderAction, Fill
    ├── config.rs               # validated SimConfig
    ├── depth.rs                # L2Book + BBO/snapshot/clear
    ├── latency.rs              # Constant/Intp latency, OrderRing, ActionRing, OrderBuses
    ├── queue.rs                # RiskAdverseQueue, ProbQueue, FifoQueues
    ├── fees.rs                 # value/quantity/flat/directional fees
    ├── risk.rs                 # max position, idempotent ids, daily kill switch
    ├── exchange.rs             # L2/L3 exchange, TIF, market/cancel/modify, partial fills
    ├── replay.rs               # Engine, Strategy, deterministic event queue
    ├── strategy.rs             # reusable Periodic strategy
    ├── sample.rs               # deterministic L2 + L3 generators
    ├── data.rs                 # CSV loader
    ├── report.rs               # JSON / CSV report writers
    ├── ffi.rs                  # C ABI for Python ctypes
    └── bin/
        ├── bench.rs            # naive vs queue-aware benchmark
        └── replay.rs           # production-style replay CLI
```

## Build, test, lint

```bash
cargo check --all-targets
cargo test
cargo clippy --all-targets -- -D warnings
cargo fmt --all -- --check
```

Expected: **45 unit tests pass**, no warnings.

## Run

```bash
# Naive mid vs queue-aware (L2)
cargo run --release --bin a1-bench -- --mode l2

# L3 market-by-order FIFO
cargo run --release --bin a1-bench -- --mode l3 --ticks 4000

# Production-style replay with JSON + fills CSV report
cargo run --release --bin a1-replay -- --ticks 10000 --seed 42 --out report.json
cargo run --release --bin a1-replay -- --csv ticks.csv --entry-ms 5 --out report.json

# Criterion micro-benchmarks
cargo bench
```

`a1-bench` options: `--ticks N`, `--seed N`, `--entry-ms N`, `--mode l2|l3`.

## Python (ctypes, stdlib only)

```bash
cargo build --release
cd python && python3 example.py
```

```python
from a1lob import tick, run_l2, version
print(version())
print(run_l2([tick(0, 0, "depth", "sell", 10.0, 5.0)]))
```

See `python/README.md` for the ABI.

## Production notes

* `SimConfig::validate` rejects bad tick/lot/range/latency/capacity/risk values before the engine
  is built.
* All external input (CSV) is parsed into `Result`; malformed rows report line numbers.
* No `unsafe` in the engine; the only `unsafe` is the FFI boundary, documented with `# Safety`.
* Deterministic replay checksum and JSON/CSV reports for auditability.
* CI runs fmt, clippy `-D warnings`, tests, release build, and a benchmark smoke test.

## Should you add a frontend?

**Short answer: not as part of the core project.** A UI is a poor fit for a deterministic,
zero-allocation simulation library:

* It adds a second runtime, state model, build pipeline, and security surface.
* It encourages mutating/visualising state that is meant to be replayed deterministically.
* The valuable outputs are already JSON/CSV reports and criterion numbers.

It is worth adding only if the goal becomes a **demo/teaching dashboard**. In that case keep it
thin and read-only: a static HTML/JS viewer that loads `report.json` + `fills.csv`, or a small
Axum server with no order-routing endpoints. Do not let the frontend own simulation state.

## Upstream cache

`.upstream_cache/hftbacktest` is a disposable shallow clone used only for reading. It is
git-ignored. Remove it when done:

```bash
rm -rf .upstream_cache
```

## Optional extensions

* npy/npz tick loaders in addition to CSV.
* Live mode (explicitly out of scope; backtest/paper only, and would require `.env` flags plus
  kill-switches per the project rules).
* A read-only static report viewer.