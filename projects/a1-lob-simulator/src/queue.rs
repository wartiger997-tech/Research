//! FIFO queue-position and order-level FIFO fill models.
//!
//! * [`RiskAdverseQueue`] / [`ProbQueue`] implement the upstream L2 `QueueModel` math: the quantity
//!   ahead of a resting order depletes as trades occur at its price, producing partial fills.
//! * [`FifoQueues`] implements the upstream `L3FIFOQueueModel` idea: strict price-time FIFO over
//!   individual orders, where every backtest order ahead of an executed venue order is filled.

use std::collections::VecDeque;

use crate::depth::L2Book;
use crate::types::{Order, OrderId, Side};

/// L2 queue-position fill model.
pub trait QueueFill {
    /// Initialise the queue position when the order is accepted.
    fn new_order(&self, order: &mut Order, book: &L2Book);
    /// A trade of `qty` occurred at the order's price.
    fn trade(&self, order: &mut Order, qty: f64);
    /// The displayed quantity at the order's price changed from `prev` to `new`.
    fn depth(&self, order: &mut Order, prev: f64, new: f64);
    /// Return the executable quantity (0 if none), consuming queue position.
    fn is_filled(&self, order: &mut Order, lot_size: f64) -> f64;
}

/// Conservative FIFO model: queue advances only on trades at the same price.
///
/// This is the upstream `RiskAdverseQueueModel`.
#[derive(Copy, Clone, Debug, Default)]
pub struct RiskAdverseQueue;

impl QueueFill for RiskAdverseQueue {
    #[inline]
    fn new_order(&self, order: &mut Order, book: &L2Book) {
        order.front_q = book.qty_at(order.side, order.price_tick);
        order.cum_trade = 0.0;
    }

    #[inline]
    fn trade(&self, order: &mut Order, qty: f64) {
        order.front_q -= qty;
        order.cum_trade += qty;
    }

    #[inline]
    fn depth(&self, order: &mut Order, _prev: f64, new: f64) {
        // We cannot be queued behind more than the level currently displays.
        order.front_q = order.front_q.min(new);
    }

    #[inline]
    fn is_filled(&self, order: &mut Order, lot_size: f64) -> f64 {
        let exec = (-order.front_q / lot_size).round();
        if exec > 0.0 {
            order.front_q = 0.0;
            exec * lot_size
        } else {
            0.0
        }
    }
}

/// Probability of the queue ahead shrinking, used by [`ProbQueue`].
pub trait ProbFn {
    fn prob(&self, front: f64, back: f64) -> f64;
}

/// `f(x) = x^n`, probability `f(back) / (f(back) + f(front))`.
#[derive(Copy, Clone, Debug)]
pub struct PowerProb {
    pub n: f64,
}

impl ProbFn for PowerProb {
    #[inline]
    fn prob(&self, front: f64, back: f64) -> f64 {
        let f = |x: f64| x.powf(self.n);
        let denom = f(back) + f(front);
        if denom <= 0.0 {
            1.0
        } else {
            f(back) / denom
        }
    }
}

/// Probabilistic queue model (upstream `ProbQueueModel`).
#[derive(Copy, Clone, Debug)]
pub struct ProbQueue<P: ProbFn> {
    prob: P,
}

impl<P: ProbFn> ProbQueue<P> {
    pub fn new(prob: P) -> Self {
        Self { prob }
    }
}

impl<P: ProbFn> QueueFill for ProbQueue<P> {
    #[inline]
    fn new_order(&self, order: &mut Order, book: &L2Book) {
        order.front_q = book.qty_at(order.side, order.price_tick);
        order.cum_trade = 0.0;
    }

    #[inline]
    fn trade(&self, order: &mut Order, qty: f64) {
        order.front_q -= qty;
        order.cum_trade += qty;
    }

    #[inline]
    fn depth(&self, order: &mut Order, prev: f64, new: f64) {
        let mut chg = prev - new;
        // Remove the part already accounted for by trades to avoid double counting.
        chg -= order.cum_trade;
        order.cum_trade = 0.0;
        if chg < 0.0 {
            order.front_q = order.front_q.min(new);
            return;
        }
        let front = order.front_q;
        let back = (prev - front).max(0.0);
        let mut prob = self.prob.prob(front, back);
        if !prob.is_finite() {
            prob = 1.0;
        }
        let est = front - (1.0 - prob) * chg + (back - prob * chg).min(0.0);
        order.front_q = est.min(new).max(0.0);
    }

    #[inline]
    fn is_filled(&self, order: &mut Order, lot_size: f64) -> f64 {
        let exec = (-order.front_q / lot_size).round();
        if exec > 0.0 {
            order.front_q = 0.0;
            exec * lot_size
        } else {
            0.0
        }
    }
}

/// One entry in an order-level FIFO queue.
#[derive(Copy, Clone, Debug)]
pub struct L3Entry {
    pub id: OrderId,
    pub qty: f64,
    /// True for orders submitted by the backtest strategy.
    pub backtest: bool,
}

/// Per-price order-level FIFO queues (upstream `L3FIFOQueueModel` storage).
#[derive(Clone, Debug)]
pub struct FifoQueues {
    base_tick: i64,
    bids: Vec<VecDeque<L3Entry>>,
    asks: Vec<VecDeque<L3Entry>>,
}

impl FifoQueues {
    /// Create queues covering `min_tick..=max_tick`.
    pub fn new(min_tick: i64, max_tick: i64) -> Self {
        let len = (max_tick - min_tick + 1) as usize;
        Self {
            base_tick: min_tick,
            bids: (0..len).map(|_| VecDeque::new()).collect(),
            asks: (0..len).map(|_| VecDeque::new()).collect(),
        }
    }

    #[inline]
    fn index(&self, tick: i64) -> usize {
        (tick - self.base_tick).clamp(0, self.bids.len() as i64 - 1) as usize
    }

    #[inline]
    fn queue(&self, side: Side, tick: i64) -> &VecDeque<L3Entry> {
        let i = self.index(tick);
        match side {
            Side::Buy => &self.bids[i],
            Side::Sell => &self.asks[i],
        }
    }

    #[inline]
    fn queue_mut(&mut self, side: Side, tick: i64) -> &mut VecDeque<L3Entry> {
        let i = self.index(tick);
        match side {
            Side::Buy => &mut self.bids[i],
            Side::Sell => &mut self.asks[i],
        }
    }

    /// Append an order at the back of its price queue.
    pub fn add(&mut self, side: Side, tick: i64, id: OrderId, qty: f64, backtest: bool) {
        self.queue_mut(side, tick)
            .push_back(L3Entry { id, qty, backtest });
    }

    /// Remove an order from its price queue. Returns `false` if not found.
    pub fn cancel(&mut self, side: Side, tick: i64, id: OrderId) -> bool {
        self.cancel_get(side, tick, id).is_some()
    }

    /// Remove an order and return its resting quantity, if found.
    pub fn cancel_get(&mut self, side: Side, tick: i64, id: OrderId) -> Option<f64> {
        let q = self.queue_mut(side, tick);
        if let Some(pos) = q.iter().position(|e| e.id == id) {
            let qty = q.remove(pos).unwrap().qty;
            Some(qty)
        } else {
            None
        }
    }

    /// Number of orders resting at a price.
    pub fn depth(&self, side: Side, tick: i64) -> usize {
        self.queue(side, tick).len()
    }

    /// Remove all orders on `side` from the queues.
    pub fn clear_orders(&mut self, side: Side) {
        match side {
            Side::Buy => {
                for q in &mut self.bids {
                    q.clear();
                }
            }
            Side::Sell => {
                for q in &mut self.asks {
                    q.clear();
                }
            }
        }
    }

    /// Fill every backtest order that is ahead of venue order `target_id` at `tick`.
    ///
    /// Venue orders before the target are skipped (they were not executed); backtest orders before
    /// the target are appended to `out` and removed. If `delete_target` is true the target venue
    /// order is removed as well. Returns the number of backtest orders filled.
    pub fn fill_ahead(
        &mut self,
        side: Side,
        tick: i64,
        target_id: OrderId,
        delete_target: bool,
        out: &mut Vec<OrderId>,
    ) -> usize {
        let q = self.queue_mut(side, tick);
        let mut i = 0;
        let mut filled = 0;
        while i < q.len() {
            let entry = q[i];
            if entry.id == target_id {
                if delete_target {
                    q.remove(i);
                }
                break;
            }
            if entry.backtest {
                q.remove(i);
                out.push(entry.id);
                filled += 1;
                // Do not advance: the next entry shifted into `i`.
            } else {
                i += 1;
            }
        }
        filled
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::{OrdType, TimeInForce};

    fn order(side: Side, price_tick: i64) -> Order {
        Order::new(
            1,
            side,
            price_tick,
            1.0,
            OrdType::Limit,
            TimeInForce::Gtc,
            0,
        )
    }

    #[test]
    fn risk_adverse_depletes_on_trade() {
        let book = L2Book::new(1.0, 1.0, 0, 200);
        let mut b = book.clone();
        b.update_bid(100.0, 10.0, 0);

        let q = RiskAdverseQueue;
        let mut o = order(Side::Buy, 100);
        q.new_order(&mut o, &b);
        assert_eq!(o.front_q, 10.0);

        q.trade(&mut o, 4.0);
        assert_eq!(q.is_filled(&mut o, 1.0), 0.0);

        q.trade(&mut o, 6.0);
        assert_eq!(o.front_q, 0.0);
        assert_eq!(q.is_filled(&mut o, 1.0), 0.0);

        // One more lot than the queue ahead -> one lot executes.
        q.trade(&mut o, 1.0);
        assert_eq!(q.is_filled(&mut o, 1.0), 1.0);
    }

    #[test]
    fn depth_shrink_caps_queue() {
        let q = RiskAdverseQueue;
        let mut o = order(Side::Buy, 100);
        o.front_q = 8.0;
        q.depth(&mut o, 10.0, 3.0);
        assert_eq!(o.front_q, 3.0);
    }

    #[test]
    fn prob_queue_executes_when_front_goes_negative() {
        let q = ProbQueue::new(PowerProb { n: 1.0 });
        let mut o = order(Side::Buy, 100);
        o.front_q = 5.0;
        q.trade(&mut o, 6.0);
        assert_eq!(q.is_filled(&mut o, 1.0), 1.0);
    }

    #[test]
    fn fifo_fills_orders_ahead_of_venue_order() {
        let mut q = FifoQueues::new(0, 200);
        q.add(Side::Buy, 100, 1, 1.0, false); // venue, first
        q.add(Side::Buy, 100, 2, 1.0, true); // ours
        q.add(Side::Buy, 100, 3, 1.0, true); // ours
        q.add(Side::Buy, 100, 4, 1.0, false); // venue, target
        q.add(Side::Buy, 100, 5, 1.0, true); // ours, behind target

        let mut filled = Vec::new();
        let n = q.fill_ahead(Side::Buy, 100, 4, true, &mut filled);
        assert_eq!(n, 2);
        assert_eq!(filled, vec![2, 3]);
        assert_eq!(q.depth(Side::Buy, 100), 2); // venue 1 + ours 5
    }

    #[test]
    fn fifo_cancel_removes_entry() {
        let mut q = FifoQueues::new(0, 200);
        q.add(Side::Sell, 100, 7, 2.0, true);
        assert!(q.cancel(Side::Sell, 100, 7));
        assert!(!q.cancel(Side::Sell, 100, 7));
        assert_eq!(q.depth(Side::Sell, 100), 0);
    }
}
