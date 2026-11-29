"""End-to-end example for the ctypes bindings."""

from a1lob import run_l2, tick, version


def main() -> None:
    print("version:", version())
    ticks = [
        tick(0, 0, "depth", "sell", 10.00, 5.0),
        tick(1_000_000, 3_000_000, "depth", "sell", 10.01, 4.0),
        tick(2_000_000, 4_000_000, "trade", "buy", 10.00, 3.0),
        tick(3_000_000, 5_000_000, "trade", "sell", 10.00, 4.0),
    ]
    metrics = run_l2(ticks, entry_ns=5_000_000, response_ns=1_000_000)
    for key, value in metrics.items():
        print(f"{key:>14}: {value}")


if __name__ == "__main__":
    main()