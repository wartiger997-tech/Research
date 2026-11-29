//! Deterministic synthetic Level-2 tick data.
//!
//! A tiny LCG keeps generation reproducible across runs and platforms. The generator emits a
//! one-sided depth update for each side plus an occasional aggressive trade, all inside a fixed
//! tick range so the fixed-array book never needs to grow.

use crate::types::{Side, Tick, TickKind};

/// Generator configuration.
#[derive(Copy, Clone, Debug)]
pub struct SampleConfig {
    pub iterations: usize,
    pub tick_size: f64,
    pub base_tick: i64,
    pub max_tick: i64,
    pub feed_latency_ns: i64,
    pub trade_every: usize,
    pub seed: u64,
}

impl Default for SampleConfig {
    fn default() -> Self {
        Self {
            iterations: 4_000,
            tick_size: 0.01,
            base_tick: 0,
            max_tick: 20_000,
            feed_latency_ns: 2_000_000, // 2 ms
            trade_every: 3,
            seed: 0x00A1_5EED,
        }
    }
}

/// Small deterministic linear congruential generator (Numerical Recipes constants).
struct Lcg(u64);

impl Lcg {
    #[inline]
    fn next_u64(&mut self) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        self.0
    }

    #[inline]
    fn next_f64(&mut self) -> f64 {
        // 53-bit mantissa in [0, 1).
        ((self.next_u64() >> 11) as f64) / ((1u64 << 53) as f64)
    }

    #[inline]
    fn range(&mut self, lo: i64, hi: i64) -> i64 {
        lo + (self.next_u64() % ((hi - lo + 1) as u64)) as i64
    }
}

/// Generate a deterministic tick stream.
pub fn generate(cfg: &SampleConfig) -> Vec<Tick> {
    let mut rng = Lcg(cfg.seed);
    let mut mid_tick = (cfg.base_tick + cfg.max_tick) / 2;
    let mut out = Vec::with_capacity(cfg.iterations * 2 + cfg.iterations / cfg.trade_every + 1);

    for i in 0..cfg.iterations {
        let ts = (i as i64) * 1_000_000; // 1 ms
        let local_ts = ts + cfg.feed_latency_ns;

        // Random walk the mid, keeping a 10-tick margin from the array edges.
        mid_tick += rng.range(-1, 1);
        mid_tick = mid_tick.clamp(cfg.base_tick + 10, cfg.max_tick - 10);

        let bid_tick = mid_tick - 1;
        let ask_tick = mid_tick + 1;
        let bid_px = bid_tick as f64 * cfg.tick_size;
        let ask_px = ask_tick as f64 * cfg.tick_size;

        let bid_qty = rng.range(1, 6) as f64;
        let ask_qty = rng.range(1, 6) as f64;

        out.push(Tick::new(
            ts,
            local_ts,
            TickKind::Depth,
            Side::Buy,
            bid_px,
            bid_qty,
        ));
        out.push(Tick::new(
            ts,
            local_ts,
            TickKind::Depth,
            Side::Sell,
            ask_px,
            ask_qty,
        ));

        if cfg.trade_every > 0 && i % cfg.trade_every == 0 {
            let aggressor_buy = rng.next_f64() < 0.5;
            let (side, px) = if aggressor_buy {
                (Side::Buy, ask_px)
            } else {
                (Side::Sell, bid_px)
            };
            let qty = rng.range(1, 5) as f64;
            out.push(Tick::new(ts, local_ts, TickKind::Trade, side, px, qty));
        }
    }
    out
}

/// Generate a deterministic Level-3 market-by-order stream (add / fill / cancel).
pub fn generate_l3(cfg: &SampleConfig) -> Vec<Tick> {
    let mut rng = Lcg(cfg.seed ^ 0x5EED_5EED);
    let mut mid_tick = (cfg.base_tick + cfg.max_tick) / 2;
    let mut active: Vec<(u64, Side, i64, f64)> = Vec::new();
    let mut next_id = 1u64;
    let mut out = Vec::with_capacity(cfg.iterations * 2 + 16);

    for i in 0..cfg.iterations {
        let ts = (i as i64) * 1_000_000;
        let local_ts = ts + cfg.feed_latency_ns;
        mid_tick += rng.range(-1, 1);
        mid_tick = mid_tick.clamp(cfg.base_tick + 10, cfg.max_tick - 10);
        let bid_tick = mid_tick - 1;
        let ask_tick = mid_tick + 1;

        if rng.next_f64() < 0.7 {
            let side = if rng.next_f64() < 0.5 {
                Side::Buy
            } else {
                Side::Sell
            };
            let tick = if side == Side::Buy {
                bid_tick
            } else {
                ask_tick
            };
            let qty = rng.range(1, 4) as f64;
            let id = next_id;
            next_id += 1;
            active.push((id, side, tick, qty));
            out.push(Tick {
                exch_ts: ts,
                local_ts,
                kind: TickKind::AddOrder,
                side,
                px: tick as f64 * cfg.tick_size,
                qty,
                order_id: id,
            });
        }

        if !active.is_empty() && rng.next_f64() < 0.5 {
            let idx = rng.range(0, active.len() as i64 - 1) as usize;
            let (id, side, tick, qty) = active[idx];
            let kind = if rng.next_f64() < 0.7 {
                TickKind::Fill
            } else {
                TickKind::CancelOrder
            };
            out.push(Tick {
                exch_ts: ts,
                local_ts,
                kind,
                side,
                px: tick as f64 * cfg.tick_size,
                qty,
                order_id: id,
            });
            active.remove(idx);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generation_is_deterministic() {
        let cfg = SampleConfig::default();
        let a = generate(&cfg);
        let b = generate(&cfg);
        assert_eq!(a.len(), b.len());
        for (x, y) in a.iter().zip(b.iter()) {
            assert_eq!(x.exch_ts, y.exch_ts);
            assert_eq!(x.local_ts, y.local_ts);
            assert_eq!(x.px, y.px);
            assert_eq!(x.qty, y.qty);
            assert_eq!(x.kind, y.kind);
            assert_eq!(x.side, y.side);
        }
    }

    #[test]
    fn timestamps_are_ordered_and_latency_positive() {
        let cfg = SampleConfig::default();
        let ticks = generate(&cfg);
        assert!(ticks.windows(2).all(|w| w[0].exch_ts <= w[1].exch_ts));
        assert!(ticks.iter().all(|t| t.local_ts > t.exch_ts));
    }

    #[test]
    fn l3_generation_is_deterministic() {
        let cfg = SampleConfig::default();
        let a = generate_l3(&cfg);
        let b = generate_l3(&cfg);
        assert_eq!(a.len(), b.len());
        assert!(a.iter().zip(b.iter()).all(|(x, y)| {
            x.exch_ts == y.exch_ts && x.kind == y.kind && x.order_id == y.order_id && x.px == y.px
        }));
        assert!(a.iter().any(|t| t.kind == TickKind::AddOrder));
        assert!(a.iter().any(|t| t.kind == TickKind::Fill));
    }
}
