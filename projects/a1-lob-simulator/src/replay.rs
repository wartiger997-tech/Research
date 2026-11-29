//! Deterministic discrete-event replay driver.
//!
//! Mirrors upstream `Backtest::goto`: local feed, exchange feed, exchange-bound orders/actions and
//! local-bound responses are merged by timestamp. Ties are broken by insertion sequence, so replay
//! is fully deterministic.

use std::cmp::Reverse;
use std::collections::BinaryHeap;

use crate::depth::L2Book;
use crate::exchange::{Exchange, Metrics};
use crate::fees::FeeModel;
use crate::latency::LatencyModel;
use crate::queue::QueueFill;
use crate::risk::RiskManager;
use crate::types::{Order, OrderAction, OrderId, Side, Tick, TickKind};

/// Strategy hook invoked on every local feed event.
pub trait Strategy {
    /// Called at `ts` with the local (delayed) book. Append actions to `out`.
    fn on_tick(&mut self, ts: i64, book: &L2Book, out: &mut Vec<OrderAction>);
}

#[derive(Copy, Clone, Debug)]
enum Ev {
    ExchFeed(usize),
    LocalFeed(usize),
    ExchOrder(Order),
    ExchAction(OrderAction),
    LocalOrder(Order),
}

/// Preallocated binary-heap event queue with a sequence tie-breaker.
struct EventQueue {
    heap: BinaryHeap<Reverse<(i64, u64)>>,
    items: Vec<Option<Ev>>,
    seq: u64,
}

impl EventQueue {
    fn with_capacity(cap: usize) -> Self {
        Self {
            heap: BinaryHeap::with_capacity(cap),
            items: Vec::with_capacity(cap),
            seq: 0,
        }
    }

    #[inline]
    fn push(&mut self, time: i64, ev: Ev) {
        let seq = self.seq;
        self.seq += 1;
        self.items.push(Some(ev));
        self.heap.push(Reverse((time, seq)));
    }

    #[inline]
    fn pop(&mut self) -> Option<(i64, Ev)> {
        let Reverse((time, seq)) = self.heap.pop()?;
        self.items[seq as usize].take().map(|ev| (time, ev))
    }
}

/// Replay engine: exchange + delayed local book + risk + event queue.
pub struct Engine<L: LatencyModel, Q: QueueFill> {
    pub exch: Exchange<L, Q>,
    local_book: L2Book,
    queue: EventQueue,
    local_orders: Vec<Option<Order>>,
    pub risk: RiskManager,
    risk_enabled: bool,
}

impl<L: LatencyModel, Q: QueueFill> Engine<L, Q> {
    /// Create an engine. `book` is cloned for the exchange and the local view.
    pub fn new(
        book: L2Book,
        latency: L,
        queue: Q,
        fee: FeeModel,
        order_capacity: usize,
        event_capacity: usize,
    ) -> Self {
        Self::with_risk(
            book,
            latency,
            queue,
            fee,
            order_capacity,
            event_capacity,
            RiskManager::new(
                f64::INFINITY,
                f64::INFINITY,
                f64::INFINITY,
                0.0,
                order_capacity,
            ),
            false,
        )
    }

    /// Create an engine with an explicit risk manager.
    #[allow(clippy::too_many_arguments)]
    pub fn with_risk(
        book: L2Book,
        latency: L,
        queue: Q,
        fee: FeeModel,
        order_capacity: usize,
        event_capacity: usize,
        risk: RiskManager,
        risk_enabled: bool,
    ) -> Self {
        let local_book = book.clone();
        Self {
            exch: Exchange::new(book, latency, queue, fee, order_capacity),
            local_book,
            queue: EventQueue::with_capacity(event_capacity),
            local_orders: vec![None; order_capacity],
            risk,
            risk_enabled,
        }
    }

    /// Run the replay to completion and return exchange metrics.
    pub fn run(&mut self, ticks: &[Tick], strategy: &mut dyn Strategy) -> Metrics {
        for (i, t) in ticks.iter().enumerate() {
            self.queue.push(t.exch_ts, Ev::ExchFeed(i));
            self.queue.push(t.local_ts, Ev::LocalFeed(i));
        }

        let mut actions: Vec<OrderAction> = Vec::with_capacity(8);

        while let Some((ts, ev)) = self.queue.pop() {
            match ev {
                Ev::ExchFeed(i) => {
                    self.exch.process_feed(&ticks[i]);
                    self.drain();
                }
                Ev::LocalFeed(i) => {
                    self.apply_local(&ticks[i]);
                    actions.clear();
                    strategy.on_tick(ts, &self.local_book, &mut actions);
                    for action in actions.iter() {
                        self.submit_action(*action, ts);
                    }
                    self.drain();
                }
                Ev::ExchOrder(order) => {
                    self.exch.process_incoming(order, ts);
                    self.drain();
                }
                Ev::ExchAction(action) => {
                    self.exch.process_action(action, ts);
                    self.drain();
                }
                Ev::LocalOrder(order) => {
                    let id = order.id as usize;
                    if id >= self.local_orders.len() {
                        self.local_orders.resize(id + 1, None);
                    }
                    if order.leaves_qty > 0.0 && order.is_active() {
                        self.local_orders[id] = Some(order);
                    } else {
                        self.local_orders[id] = None;
                    }
                }
            }
        }

        let mid = self.local_book.mid();
        if mid.is_finite() {
            self.risk.mark(self.exch.equity(mid));
        }
        self.exch.metrics
    }

    /// Submit an action, applying risk checks for new orders.
    pub fn submit_action(&mut self, action: OrderAction, ts: i64) {
        if self.risk_enabled {
            if let OrderAction::New(req) = action {
                if !self.risk.register(req.id) {
                    return;
                }
                if self
                    .risk
                    .check(req.qty, req.side, self.exch.position)
                    .is_err()
                {
                    return;
                }
            }
        }
        self.exch.submit_action(action, ts);
    }

    fn apply_local(&mut self, tick: &Tick) {
        let level = self.local_book.price_to_tick(tick.px);
        match tick.kind {
            TickKind::Depth => match tick.side {
                Side::Buy => {
                    self.local_book.update_bid(tick.px, tick.qty, tick.local_ts);
                }
                Side::Sell => {
                    self.local_book.update_ask(tick.px, tick.qty, tick.local_ts);
                }
            },
            TickKind::Bbo => match tick.side {
                Side::Buy => {
                    self.local_book
                        .update_best_bid(tick.px, tick.qty, tick.local_ts);
                }
                Side::Sell => {
                    self.local_book
                        .update_best_ask(tick.px, tick.qty, tick.local_ts);
                }
            },
            TickKind::Snapshot => {
                self.local_book
                    .apply_snapshot(tick.side, tick.px, tick.qty, tick.local_ts);
            }
            TickKind::Clear => self.local_book.clear(tick.side),
            TickKind::AddOrder => {
                let cur = self.local_book.qty_at(tick.side, level);
                self.set_local_level(tick.side, level, cur + tick.qty, tick.local_ts);
            }
            TickKind::CancelOrder | TickKind::Fill => {
                let cur = self.local_book.qty_at(tick.side, level);
                self.set_local_level(tick.side, level, (cur - tick.qty).max(0.0), tick.local_ts);
            }
            TickKind::ModifyOrder => {
                self.set_local_level(tick.side, level, tick.qty, tick.local_ts);
            }
            TickKind::Trade => {}
        }
    }

    fn set_local_level(&mut self, side: Side, level: i64, qty: f64, ts: i64) {
        let px = self.local_book.tick_to_price(level);
        match side {
            Side::Buy => {
                self.local_book.update_bid(px, qty, ts);
            }
            Side::Sell => {
                self.local_book.update_ask(px, qty, ts);
            }
        }
    }

    /// Move due orders/actions from the transport rings into the event queue.
    fn drain(&mut self) {
        while let Some((order, due)) = self.exch.buses.to_exch.pop() {
            self.queue.push(due, Ev::ExchOrder(order));
        }
        while let Some((action, due)) = self.exch.buses.to_exch_actions.pop() {
            self.queue.push(due, Ev::ExchAction(action));
        }
        while let Some((order, due)) = self.exch.buses.to_local.pop() {
            self.queue.push(due, Ev::LocalOrder(order));
        }
    }

    /// The local (delayed) book.
    #[inline]
    pub fn local_book(&self) -> &L2Book {
        &self.local_book
    }

    /// Local order state by id.
    #[inline]
    pub fn local_order(&self, id: OrderId) -> Option<Order> {
        self.local_orders.get(id as usize).copied().flatten()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::latency::ConstantLatency;
    use crate::queue::RiskAdverseQueue;
    use crate::sample::{generate, SampleConfig};
    use crate::types::OrderRequest;

    struct OneShot {
        id: OrderId,
        side: Side,
        qty: f64,
        fired: bool,
    }

    impl Strategy for OneShot {
        fn on_tick(&mut self, _ts: i64, book: &L2Book, out: &mut Vec<OrderAction>) {
            if self.fired {
                return;
            }
            let px = match self.side {
                Side::Buy => book.best_bid(),
                Side::Sell => book.best_ask(),
            };
            if px.is_finite() {
                out.push(OrderAction::New(OrderRequest::limit(
                    self.id, self.side, px, self.qty,
                )));
                self.fired = true;
            }
        }
    }

    fn engine() -> Engine<ConstantLatency, RiskAdverseQueue> {
        let book = L2Book::new(0.01, 1.0, 0, 20_000);
        Engine::new(
            book,
            ConstantLatency::new(5_000_000, 1_000_000),
            RiskAdverseQueue,
            FeeModel::new(0.0001, 0.0005),
            64,
            64,
        )
    }

    #[test]
    fn replay_is_deterministic() {
        let ticks = generate(&SampleConfig::default());
        let mut a = engine();
        let mut sa = OneShot {
            id: 1,
            side: Side::Buy,
            qty: 1.0,
            fired: false,
        };
        let ma = a.run(&ticks, &mut sa);

        let mut b = engine();
        let mut sb = OneShot {
            id: 1,
            side: Side::Buy,
            qty: 1.0,
            fired: false,
        };
        let mb = b.run(&ticks, &mut sb);

        assert_eq!(ma.fills, mb.fills);
        assert_eq!(ma.exec_qty.to_bits(), mb.exec_qty.to_bits());
        assert_eq!(ma.checksum.to_bits(), mb.checksum.to_bits());
    }

    #[test]
    fn latency_delays_order_arrival() {
        let ticks = vec![
            Tick::new(0, 0, TickKind::Depth, Side::Sell, 10.0, 5.0),
            Tick::new(1_000_000, 3_000_000, TickKind::Depth, Side::Sell, 10.0, 5.0),
        ];
        let mut eng = Engine::new(
            L2Book::new(0.01, 1.0, 0, 20_000),
            ConstantLatency::new(5_000_000, 1_000_000),
            RiskAdverseQueue,
            FeeModel::new(0.0, 0.0),
            8,
            16,
        );
        let mut s = OneShot {
            id: 1,
            side: Side::Buy,
            qty: 1.0,
            fired: false,
        };
        let m = eng.run(&ticks, &mut s);
        assert_eq!(m.fills, 0);
    }

    #[test]
    fn risk_blocks_duplicate_and_oversized() {
        use crate::risk::RiskManager;
        let ticks = generate(&SampleConfig::default());
        let risk = RiskManager::new(1.0, 1.0, 1_000_000.0, 100_000.0, 64);
        let mut eng = Engine::with_risk(
            L2Book::new(0.01, 1.0, 0, 20_000),
            ConstantLatency::new(0, 0),
            RiskAdverseQueue,
            FeeModel::new(0.0, 0.0),
            64,
            64,
            risk,
            true,
        );
        let mut s = OneShot {
            id: 1,
            side: Side::Buy,
            qty: 5.0,
            fired: false,
        };
        let m = eng.run(&ticks, &mut s);
        assert_eq!(m.fills, 0, "order exceeds max_order_qty");
    }
}
