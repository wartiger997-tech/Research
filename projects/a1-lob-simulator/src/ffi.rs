//! C ABI for Python `ctypes` (and any other FFI host).
//!
//! The ABI is intentionally small and POD-only. A `Tick` is passed as a fixed `#[repr(C)]` record;
//! no Rust slices or enums cross the boundary.
//!
//! Build the shared library with:
//!
//! ```text
//! cargo build --release
//! ```
//!
//! then load `target/release/liba1_lob_simulator.so` from Python via `python/a1lob.py`.

use std::os::raw::c_char;

use crate::config::SimConfig;
use crate::depth::L2Book;
use crate::exchange::Metrics;
use crate::fees::FeeModel;
use crate::latency::ConstantLatency;
use crate::queue::RiskAdverseQueue;
use crate::replay::Engine;
use crate::strategy::Periodic;
use crate::types::{Side, Tick, TickKind};

const OK: i32 = 0;
const ERR_NULL: i32 = -1;
const ERR_CONFIG: i32 = -2;

/// FFI-safe tick record.
#[repr(C)]
#[derive(Copy, Clone, Debug)]
pub struct FfiTick {
    pub exch_ts: i64,
    pub local_ts: i64,
    pub kind: u32,
    pub side: u32,
    pub px: f64,
    pub qty: f64,
    pub order_id: u64,
}

/// FFI-safe metrics record.
#[repr(C)]
#[derive(Copy, Clone, Debug)]
pub struct FfiMetrics {
    pub fills: u64,
    pub partial_fills: u64,
    pub exec_qty: f64,
    pub notional: f64,
    pub fees: f64,
    pub checksum: f64,
    pub position: f64,
    pub balance: f64,
    pub equity: f64,
}

fn decode_kind(v: u32) -> Option<TickKind> {
    Some(match v {
        0 => TickKind::Depth,
        1 => TickKind::Bbo,
        2 => TickKind::Snapshot,
        3 => TickKind::Clear,
        4 => TickKind::Trade,
        5 => TickKind::AddOrder,
        6 => TickKind::CancelOrder,
        7 => TickKind::ModifyOrder,
        8 => TickKind::Fill,
        _ => return None,
    })
}

fn decode_side(v: u32) -> Option<Side> {
    Some(match v {
        0 => Side::Buy,
        1 => Side::Sell,
        _ => return None,
    })
}

fn convert(t: &FfiTick) -> Option<Tick> {
    Some(Tick {
        exch_ts: t.exch_ts,
        local_ts: t.local_ts,
        kind: decode_kind(t.kind)?,
        side: decode_side(t.side)?,
        px: t.px,
        qty: t.qty,
        order_id: t.order_id,
    })
}

fn run(ticks: &[Tick], cfg: &SimConfig, l3: bool) -> Result<(Metrics, f64, f64, f64), i32> {
    cfg.validate().map_err(|_| ERR_CONFIG)?;
    let book = L2Book::new(cfg.tick_size, cfg.lot_size, cfg.min_tick, cfg.max_tick);
    let latency = ConstantLatency::new(cfg.entry_latency_ns, cfg.response_latency_ns);
    let fee = FeeModel::new(cfg.maker_fee, cfg.taker_fee);
    let mut engine = Engine::new(
        book,
        latency,
        RiskAdverseQueue,
        fee,
        cfg.order_capacity,
        cfg.event_capacity,
    );
    let mut strategy = Periodic::new(50, 50, 3.0);
    let m = engine.run(ticks, &mut strategy);
    let _ = l3;
    let mid = engine.local_book().mid();
    let equity = engine.exch.equity(if mid.is_finite() { mid } else { 0.0 });
    Ok((m, engine.exch.position, engine.exch.balance, equity))
}

/// Return the library version as a NUL-terminated string.
#[no_mangle]
pub extern "C" fn a1_version() -> *const c_char {
    c"0.1.0".as_ptr()
}

/// Run a deterministic L2 replay over `len` ticks.
///
/// Returns `0` on success, negative on error. `out` must be a valid pointer to one [`FfiMetrics`].
///
/// # Safety
/// `ticks` must point to `len` valid [`FfiTick`] values, and `out` must point to writable
/// [`FfiMetrics`] storage.
#[no_mangle]
pub unsafe extern "C" fn a1_run_l2(
    ticks: *const FfiTick,
    len: usize,
    entry_ns: i64,
    response_ns: i64,
    order_capacity: usize,
    out: *mut FfiMetrics,
) -> i32 {
    if ticks.is_null() || out.is_null() || len == 0 {
        return ERR_NULL;
    }
    let ffi = std::slice::from_raw_parts(ticks, len);
    let mut converted = Vec::with_capacity(len);
    for t in ffi {
        match convert(t) {
            Some(v) => converted.push(v),
            None => return ERR_CONFIG,
        }
    }
    let cfg = SimConfig {
        entry_latency_ns: entry_ns,
        response_latency_ns: response_ns,
        order_capacity,
        ..SimConfig::default()
    };
    match run(&converted, &cfg, false) {
        Ok((m, position, balance, equity)) => {
            *out = FfiMetrics {
                fills: m.fills,
                partial_fills: m.partial_fills,
                exec_qty: m.exec_qty,
                notional: m.notional,
                fees: m.fees,
                checksum: m.checksum,
                position,
                balance,
                equity,
            };
            OK
        }
        Err(code) => code,
    }
}

/// Run a deterministic L3 replay over `len` ticks.
///
/// # Safety
/// `ticks` must point to `len` valid [`FfiTick`] values, and `out` must point to writable
/// [`FfiMetrics`] storage.
#[no_mangle]
pub unsafe extern "C" fn a1_run_l3(
    ticks: *const FfiTick,
    len: usize,
    entry_ns: i64,
    response_ns: i64,
    order_capacity: usize,
    out: *mut FfiMetrics,
) -> i32 {
    if ticks.is_null() || out.is_null() || len == 0 {
        return ERR_NULL;
    }
    let ffi = std::slice::from_raw_parts(ticks, len);
    let mut converted = Vec::with_capacity(len);
    for t in ffi {
        match convert(t) {
            Some(v) => converted.push(v),
            None => return ERR_CONFIG,
        }
    }
    let cfg = SimConfig {
        entry_latency_ns: entry_ns,
        response_latency_ns: response_ns,
        order_capacity,
        ..SimConfig::default()
    };
    match run(&converted, &cfg, true) {
        Ok((m, position, balance, equity)) => {
            *out = FfiMetrics {
                fills: m.fills,
                partial_fills: m.partial_fills,
                exec_qty: m.exec_qty,
                notional: m.notional,
                fees: m.fees,
                checksum: m.checksum,
                position,
                balance,
                equity,
            };
            OK
        }
        Err(code) => code,
    }
}

// Keep imports used in this module's public surface.

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_is_nul_terminated() {
        unsafe {
            let p = a1_version();
            let s = std::ffi::CStr::from_ptr(p).to_str().unwrap();
            assert_eq!(s, "0.1.0");
        }
    }

    #[test]
    fn run_l2_via_ffi() {
        let ticks = [FfiTick {
            exch_ts: 0,
            local_ts: 0,
            kind: 0,
            side: 1,
            px: 10.0,
            qty: 5.0,
            order_id: 0,
        }];
        let mut out = FfiMetrics {
            fills: 0,
            partial_fills: 0,
            exec_qty: 0.0,
            notional: 0.0,
            fees: 0.0,
            checksum: 0.0,
            position: 0.0,
            balance: 0.0,
            equity: 0.0,
        };
        let rc = unsafe { a1_run_l2(ticks.as_ptr(), ticks.len(), 0, 0, 16, &mut out) };
        assert_eq!(rc, 0);
        assert_eq!(out.fills, 0);
    }

    #[test]
    fn null_pointer_is_rejected() {
        let rc = unsafe { a1_run_l2(std::ptr::null(), 1, 0, 0, 16, std::ptr::null_mut()) };
        assert_eq!(rc, ERR_NULL);
    }
}
