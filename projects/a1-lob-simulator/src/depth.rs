//! Deterministic Level-2 order book.
//!
//! Mirrors upstream `ROIVectorMarketDepth`: two `Vec<f64>` ladders indexed by
//! `tick - base_tick`. Updates are O(1) and allocation-free after construction.

use crate::types::{Side, INVALID_MAX, INVALID_MIN};

/// Fixed-range Level-2 price ladder.
///
/// All ticks outside `[base_tick, base_tick + len)` are clamped to the nearest edge. The sample
/// data is generated inside the configured range, so clamping is only a safety net.
#[derive(Clone, Debug)]
pub struct L2Book {
    tick_size: f64,
    lot_size: f64,
    base_tick: i64,
    bids: Vec<f64>,
    asks: Vec<f64>,
    best_bid_tick: i64,
    best_ask_tick: i64,
    timestamp: i64,
}

impl L2Book {
    /// Build an empty book covering `min_tick..=max_tick` (inclusive).
    ///
    /// # Panics
    /// If `max_tick < min_tick`, `tick_size <= 0`, or `lot_size <= 0`.
    pub fn new(tick_size: f64, lot_size: f64, min_tick: i64, max_tick: i64) -> Self {
        assert!(tick_size > 0.0, "tick_size must be positive");
        assert!(lot_size > 0.0, "lot_size must be positive");
        assert!(max_tick >= min_tick, "max_tick must be >= min_tick");
        let len = (max_tick - min_tick + 1) as usize;
        Self {
            tick_size,
            lot_size,
            base_tick: min_tick,
            bids: vec![0.0; len],
            asks: vec![0.0; len],
            best_bid_tick: INVALID_MIN,
            best_ask_tick: INVALID_MAX,
            timestamp: 0,
        }
    }

    #[inline]
    pub fn tick_size(&self) -> f64 {
        self.tick_size
    }

    #[inline]
    pub fn lot_size(&self) -> f64 {
        self.lot_size
    }

    #[inline]
    pub fn base_tick(&self) -> i64 {
        self.base_tick
    }

    #[inline]
    pub fn max_tick(&self) -> i64 {
        self.base_tick + self.bids.len() as i64 - 1
    }

    #[inline]
    pub fn timestamp(&self) -> i64 {
        self.timestamp
    }

    /// Convert a price to the nearest tick.
    #[inline]
    pub fn price_to_tick(&self, px: f64) -> i64 {
        (px / self.tick_size).round() as i64
    }

    /// Convert a tick to a price.
    #[inline]
    pub fn tick_to_price(&self, tick: i64) -> f64 {
        tick as f64 * self.tick_size
    }

    /// Number of price slots in the ladder.
    #[inline]
    pub fn len(&self) -> usize {
        self.bids.len()
    }

    /// Always `false` for a constructed book (the ladder has at least one slot).
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.bids.is_empty()
    }

    /// Array index for a tick (clamped to the configured range).
    #[inline]
    pub(crate) fn index(&self, tick: i64) -> usize {
        (tick - self.base_tick).clamp(0, self.bids.len() as i64 - 1) as usize
    }

    /// Quantity resting at `tick` on `side`.
    #[inline]
    pub fn qty_at(&self, side: Side, tick: i64) -> f64 {
        let i = self.index(tick);
        match side {
            Side::Buy => self.bids[i],
            Side::Sell => self.asks[i],
        }
    }

    /// Best bid price, or `f64::NAN` if empty.
    #[inline]
    pub fn best_bid(&self) -> f64 {
        if self.best_bid_tick == INVALID_MIN {
            f64::NAN
        } else {
            self.tick_to_price(self.best_bid_tick)
        }
    }

    /// Best ask price, or `f64::NAN` if empty.
    #[inline]
    pub fn best_ask(&self) -> f64 {
        if self.best_ask_tick == INVALID_MAX {
            f64::NAN
        } else {
            self.tick_to_price(self.best_ask_tick)
        }
    }

    #[inline]
    pub fn best_bid_tick(&self) -> i64 {
        self.best_bid_tick
    }

    #[inline]
    pub fn best_ask_tick(&self) -> i64 {
        self.best_ask_tick
    }

    /// Quantity at the best bid (0 if empty).
    #[inline]
    pub fn best_bid_qty(&self) -> f64 {
        if self.best_bid_tick == INVALID_MIN {
            0.0
        } else {
            self.bids[self.index(self.best_bid_tick)]
        }
    }

    /// Quantity at the best ask (0 if empty).
    #[inline]
    pub fn best_ask_qty(&self) -> f64 {
        if self.best_ask_tick == INVALID_MAX {
            0.0
        } else {
            self.asks[self.index(self.best_ask_tick)]
        }
    }

    /// Mid price, or `f64::NAN` if either side is empty.
    #[inline]
    pub fn mid(&self) -> f64 {
        if self.best_bid_tick == INVALID_MIN || self.best_ask_tick == INVALID_MAX {
            f64::NAN
        } else {
            (self.best_bid() + self.best_ask()) * 0.5
        }
    }

    /// Update the bid ladder.
    ///
    /// Returns `(prev_best_tick, new_best_tick, prev_qty_at_tick, new_qty_at_tick)`.
    pub fn update_bid(&mut self, px: f64, qty: f64, ts: i64) -> (i64, i64, f64, f64) {
        let tick = self.price_to_tick(px);
        let prev_best = self.best_bid_tick;
        let i = self.index(tick);
        let prev_qty = self.bids[i];
        let new_qty = if (qty / self.lot_size).round() == 0.0 {
            0.0
        } else {
            qty
        };
        self.bids[i] = new_qty;
        self.timestamp = ts;

        if new_qty > 0.0 && tick > self.best_bid_tick {
            self.best_bid_tick = tick;
        } else if tick == self.best_bid_tick && new_qty <= 0.0 {
            // Best level removed: scan down for the next populated level.
            let mut t = self.best_bid_tick - 1;
            while t >= self.base_tick {
                if self.bids[self.index(t)] > 0.0 {
                    break;
                }
                t -= 1;
            }
            self.best_bid_tick = if t >= self.base_tick { t } else { INVALID_MIN };
        }
        (prev_best, self.best_bid_tick, prev_qty, new_qty)
    }

    /// Update the ask ladder.
    ///
    /// Returns `(prev_best_tick, new_best_tick, prev_qty_at_tick, new_qty_at_tick)`.
    pub fn update_ask(&mut self, px: f64, qty: f64, ts: i64) -> (i64, i64, f64, f64) {
        let tick = self.price_to_tick(px);
        let prev_best = self.best_ask_tick;
        let i = self.index(tick);
        let prev_qty = self.asks[i];
        let new_qty = if (qty / self.lot_size).round() == 0.0 {
            0.0
        } else {
            qty
        };
        self.asks[i] = new_qty;
        self.timestamp = ts;

        if new_qty > 0.0 && tick < self.best_ask_tick {
            self.best_ask_tick = tick;
        } else if tick == self.best_ask_tick && new_qty <= 0.0 {
            let mut t = self.best_ask_tick + 1;
            while t <= self.max_tick() {
                if self.asks[self.index(t)] > 0.0 {
                    break;
                }
                t += 1;
            }
            self.best_ask_tick = if t <= self.max_tick() { t } else { INVALID_MAX };
        }
        (prev_best, self.best_ask_tick, prev_qty, new_qty)
    }

    /// Drop all levels on `side` (or both for `Side::Buy` + `Side::Sell` via two calls).
    pub fn clear(&mut self, side: Side) {
        match side {
            Side::Buy => {
                self.bids.fill(0.0);
                self.best_bid_tick = INVALID_MIN;
            }
            Side::Sell => {
                self.asks.fill(0.0);
                self.best_ask_tick = INVALID_MAX;
            }
        }
    }

    /// L1/BBO update: replace the best level on one side.
    pub fn update_best_bid(&mut self, px: f64, qty: f64, ts: i64) -> (i64, i64, f64, f64) {
        let tick = self.price_to_tick(px);
        if self.best_bid_tick != INVALID_MIN && self.best_bid_tick != tick {
            let old = self.index(self.best_bid_tick);
            self.bids[old] = 0.0;
        }
        self.update_bid(px, qty, ts)
    }

    /// L1/BBO update: replace the best level on one side.
    pub fn update_best_ask(&mut self, px: f64, qty: f64, ts: i64) -> (i64, i64, f64, f64) {
        let tick = self.price_to_tick(px);
        if self.best_ask_tick != INVALID_MAX && self.best_ask_tick != tick {
            let old = self.index(self.best_ask_tick);
            self.asks[old] = 0.0;
        }
        self.update_ask(px, qty, ts)
    }

    /// Apply one snapshot level (insert or overwrite).
    pub fn apply_snapshot(&mut self, side: Side, px: f64, qty: f64, ts: i64) {
        match side {
            Side::Buy => {
                self.update_bid(px, qty, ts);
            }
            Side::Sell => {
                self.update_ask(px, qty, ts);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_book_has_sentinels() {
        let book = L2Book::new(0.01, 1.0, 0, 100);
        assert_eq!(book.best_bid_tick(), INVALID_MIN);
        assert_eq!(book.best_ask_tick(), INVALID_MAX);
        assert!(book.mid().is_nan());
    }

    #[test]
    fn update_tracks_best_and_removal() {
        let mut book = L2Book::new(0.01, 1.0, 0, 20_000);
        book.update_bid(10.0, 5.0, 1);
        assert_eq!(book.best_bid_tick(), 1000);
        assert_eq!(book.qty_at(Side::Buy, 1000), 5.0);

        book.update_bid(9.0, 3.0, 2);
        assert_eq!(book.best_bid_tick(), 1000, "lower level must not move best");

        book.update_bid(10.0, 0.0, 3);
        assert_eq!(book.best_bid_tick(), 900, "best removal scans down");
    }

    #[test]
    fn ask_removal_scans_up() {
        let mut book = L2Book::new(0.01, 1.0, 0, 20_000);
        book.update_ask(10.0, 5.0, 1);
        book.update_ask(11.0, 2.0, 2);
        assert_eq!(book.best_ask_tick(), 1000);
        book.update_ask(10.0, 0.0, 3);
        assert_eq!(book.best_ask_tick(), 1100);
    }

    #[test]
    fn lot_rounding_drops_dust() {
        let mut book = L2Book::new(0.01, 1.0, 0, 20_000);
        book.update_bid(10.0, 0.4, 1);
        assert_eq!(book.best_bid_tick(), INVALID_MIN);
    }
}
