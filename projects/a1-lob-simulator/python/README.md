# Python bindings (ctypes, stdlib only)

The Rust crate builds a C ABI shared library (`cdylib`) alongside the Rust library. The wrapper in
`a1lob.py` uses only the Python standard library.

## Build

```bash
cargo build --release
```

The library is written to `target/release/liba1_lob_simulator.so` (`.dylib` on macOS,
`.dll` on Windows).

## Use

```python
from a1lob import tick, run_l2, run_l3, version

print(version())

ticks = [
    tick(0, 0, "depth", "sell", 10.0, 5.0),
    tick(1_000_000, 3_000_000, "trade", "buy", 10.0, 2.0),
]
print(run_l2(ticks, entry_ns=5_000_000, response_ns=1_000_000))
```

Set `A1_LIB=/path/to/liba1_lob_simulator.so` to load a library from a custom location.

## ABI

```c
int32_t a1_run_l2(const FfiTick *ticks, size_t len,
                  int64_t entry_ns, int64_t response_ns,
                  size_t order_capacity, FfiMetrics *out);
int32_t a1_run_l3(const FfiTick *ticks, size_t len,
                  int64_t entry_ns, int64_t response_ns,
                  size_t order_capacity, FfiMetrics *out);
const char *a1_version(void);
```

`kind`: 0=depth, 1=bbo, 2=snapshot, 3=clear, 4=trade, 5=add, 6=cancel, 7=modify, 8=fill.
`side`: 0=buy, 1=sell. Return code 0 = success, -1 = null argument, -2 = invalid config.