"""Minimal ctypes wrapper around the A1 LOB simulator C ABI.

Build the shared library first::

    cargo build --release

Then::

    from a1lob import run_l2, tick
    ticks = [tick(0, 0, "depth", "sell", 10.0, 5.0)]
    print(run_l2(ticks, entry_ns=5_000_000, response_ns=1_000_000))

The wrapper is dependency-free (stdlib only) and never touches the network.
"""

from __future__ import annotations

import ctypes
import os
import sys
from pathlib import Path
from typing import Iterable, Union

_KIND = {
    "depth": 0,
    "bbo": 1,
    "snapshot": 2,
    "clear": 3,
    "trade": 4,
    "add": 5,
    "cancel": 6,
    "modify": 7,
    "fill": 8,
}
_SIDE = {"buy": 0, "sell": 1}


class FfiTick(ctypes.Structure):
    _fields_ = [
        ("exch_ts", ctypes.c_int64),
        ("local_ts", ctypes.c_int64),
        ("kind", ctypes.c_uint32),
        ("side", ctypes.c_uint32),
        ("px", ctypes.c_double),
        ("qty", ctypes.c_double),
        ("order_id", ctypes.c_uint64),
    ]


class FfiMetrics(ctypes.Structure):
    _fields_ = [
        ("fills", ctypes.c_uint64),
        ("partial_fills", ctypes.c_uint64),
        ("exec_qty", ctypes.c_double),
        ("notional", ctypes.c_double),
        ("fees", ctypes.c_double),
        ("checksum", ctypes.c_double),
        ("position", ctypes.c_double),
        ("balance", ctypes.c_double),
        ("equity", ctypes.c_double),
    ]


def _library() -> ctypes.CDLL:
    name = {
        "win32": "a1_lob_simulator.dll",
        "darwin": "liba1_lob_simulator.dylib",
    }.get(sys.platform, "liba1_lob_simulator.so")
    candidates = [
        Path(__file__).resolve().parent.parent / "target" / "release" / name,
        Path(__file__).resolve().parent.parent / "target" / "debug" / name,
        Path(os.environ.get("A1_LIB", "")) if os.environ.get("A1_LIB") else None,
    ]
    for path in candidates:
        if path and path.exists():
            return ctypes.CDLL(str(path))
    raise FileNotFoundError(
        f"could not find {name}; run `cargo build --release` and set A1_LIB if needed"
    )


_LIB = _library()
_LIB.a1_version.restype = ctypes.c_char_p
_LIB.a1_run_l2.argtypes = [
    ctypes.POINTER(FfiTick),
    ctypes.c_size_t,
    ctypes.c_int64,
    ctypes.c_int64,
    ctypes.c_size_t,
    ctypes.POINTER(FfiMetrics),
]
_LIB.a1_run_l2.restype = ctypes.c_int
_LIB.a1_run_l3.argtypes = _LIB.a1_run_l2.argtypes
_LIB.a1_run_l3.restype = ctypes.c_int


def version() -> str:
    return _LIB.a1_version().decode()


def tick(
    exch_ts: int,
    local_ts: int,
    kind: str,
    side: str,
    px: float,
    qty: float,
    order_id: int = 0,
) -> FfiTick:
    return FfiTick(
        int(exch_ts),
        int(local_ts),
        _KIND[kind.lower()],
        _SIDE[side.lower()],
        float(px),
        float(qty),
        int(order_id),
    )


TickLike = Union[FfiTick, tuple]


def _as_ffi(t: TickLike) -> FfiTick:
    if isinstance(t, FfiTick):
        return t
    return tick(*t)


def _run(fn, ticks: Iterable[TickLike], entry_ns: int, response_ns: int, order_capacity: int) -> dict:
    arr = (FfiTick * len(ticks))(*[_as_ffi(t) for t in ticks]) if ticks else None
    out = FfiMetrics()
    rc = fn(
        arr,
        len(ticks),
        int(entry_ns),
        int(response_ns),
        int(order_capacity),
        ctypes.byref(out),
    )
    if rc != 0:
        raise RuntimeError(f"a1 run failed with code {rc}")
    return {name: getattr(out, name) for name, _ in FfiMetrics._fields_}


def run_l2(ticks: Iterable[TickLike], entry_ns: int = 5_000_000, response_ns: int = 1_000_000, order_capacity: int = 1024) -> dict:
    return _run(_LIB.a1_run_l2, list(ticks), entry_ns, response_ns, order_capacity)


def run_l3(ticks: Iterable[TickLike], entry_ns: int = 5_000_000, response_ns: int = 1_000_000, order_capacity: int = 1024) -> dict:
    return _run(_LIB.a1_run_l3, list(ticks), entry_ns, response_ns, order_capacity)


if __name__ == "__main__":
    print("a1-lob-simulator", version())
    demo = [tick(0, 0, "depth", "sell", 10.0, 5.0)]
    print(run_l2(demo))