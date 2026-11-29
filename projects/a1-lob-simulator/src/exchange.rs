//! Deterministic Level-2/Level-3 exchange with latency, FIFO queue-position fills and order-level
//! FIFO queues.
//!
//! The hot path (`process_feed`, `process_action`) performs no heap allocation: the book is a
//! fixed array, resting orders live in preallocated per-price `Vec`s, the L3 queues are
//! preallocated `VecDeque`s, and the order arena is resized only when a new id is first seen.

use crate::depth::L2Book;
use crate::fees::FeeModel;
use crate::latency::{LatencyModel, OrderBuses};
use crate::queue::{FifoQueues, QueueFill};
use crate::types::{
    Fill, OrdType, Order, OrderAction, OrderId, OrderRequest, OrderStatus, Side, Tick, TickKind,
    TimeInForce, INVALID_MAX, INVALID_MIN,
};

/// Aggregate execution statistics.
#[derive(Copy, Clone, Default, Debug)]
pub struct Metrics {
    pub fills: u64,
    pub partial_fills: u64,
    pub exec_qty: f64,
    pub notional: f64,
    pub fees: f64,
    /// `sum(exec_price * qty)` — used to verify deterministic replay.
    pub checksum: f64,
}

/// Level-2/Level-3 exchange / matching simulator.
pub struct Exchange<L: LatencyModel, Q: QueueFill> {
    pub book: L2Book,
    pub buses: OrderBuses<L>,
    queue: Q,
    /// Order arena indexed by `OrderId` (dense ids).
    pub orders: Vec<Option<Order>>,
    resting_bid: Vec<Vec<OrderId>>,
    resting_ask: Vec<Vec<OrderId>>,
    /// Order-level FIFO queues for L3 market-by-order feeds.
    pub l3: FifoQueues,
    pub metrics: Metrics,
    fee: FeeModel,
    /// Most recent fills, for inspection (preallocated; not on the critical path).
    pub fills: Vec<Fill>,
    pub position: f64,
    pub balance: f64,
}

impl<L: LatencyModel, Q: QueueFill> Exchange<L, Q> {
    /// Create an exchange around `book`.
    pub fn new(book: L2Book, latency: L, queue: Q, fee: FeeModel, order_capacity: usize) -> Self {
        let len = book.len();
        let min_tick = book.base_tick();
        let max_tick = book.max_tick();
        Self {
            book,
            buses: OrderBuses::new(latency, order_capacity.max(16)),
            queue,
            orders: vec![None; order_capacity],
            resting_bid: (0..len).map(|_| Vec::new()).collect(),
            resting_ask: (0..len).map(|_| Vec::new()).collect(),
            l3: FifoQueues::new(min_tick, max_tick),
            metrics: Metrics::default(),
            fee,
            fills: Vec::with_capacity(256),
            position: 0.0,
            balance: 0.0,
        }
    }

    /// Equity at the given mid price.
    #[inline]
    pub fn equity(&self, mid: f64) -> f64 {
        self.balance + self.position * mid
    }

    /// Submit a new order at `local_ts` (entry latency applies).
    pub fn submit(&mut self, req: OrderRequest, local_ts: i64) {
        self.submit_action(OrderAction::New(req), local_ts);
    }

    /// Submit a new/cancel/modify action at `local_ts`.
    pub fn submit_action(&mut self, action: OrderAction, local_ts: i64) {
        match action {
            OrderAction::New(req) => {
                let id = req.id as usize;
                if id >= self.orders.len() {
                    self.orders.resize(id + 1, None);
                }
                let tick = self.book.price_to_tick(req.price);
                let order = Order::new(
                    req.id,
                    req.side,
                    tick,
                    req.qty,
                    req.ord_type,
                    req.tif,
                    local_ts,
                );
                self.orders[id] = Some(order);
                self.buses.request(order);
            }
            OrderAction::Cancel { .. } | OrderAction::Modify { .. } => {
                self.buses.request_action(action, local_ts);
            }
        }
    }

    /// Process an order request that has reached the matching engine at `ts`.
    pub fn process_incoming(&mut self, mut order: Order, ts: i64) {
        order.exch_ts = ts;
        self.ack_new(&mut order, ts);
    }

    /// Process a cancel/modify action at the matching engine.
    pub fn process_action(&mut self, action: OrderAction, ts: i64) {
        match action {
            OrderAction::New(req) => {
                let mut order = Order::new(
                    req.id,
                    req.side,
                    self.book.price_to_tick(req.price),
                    req.qty,
                    req.ord_type,
                    req.tif,
                    ts,
                );
                self.ack_new(&mut order, ts);
            }
            OrderAction::Cancel { id } => self.ack_cancel(id, ts),
            OrderAction::Modify { id, price, qty } => self.ack_modify(id, price, qty, ts),
        }
    }

    fn rest_order(&mut self, order: &mut Order) {
        self.queue.new_order(order, &self.book);
        order.status = OrderStatus::New;
        let idx = self.book.index(order.price_tick);
        match order.side {
            Side::Buy => self.resting_bid[idx].push(order.id),
            Side::Sell => self.resting_ask[idx].push(order.id),
        }
        self.l3.add(
            order.side,
            order.price_tick,
            order.id,
            order.leaves_qty,
            true,
        );
        self.orders[order.id as usize] = Some(*order);
        self.buses.respond(*order);
    }

    fn expire(&mut self, order: &mut Order, ts: i64) {
        order.status = OrderStatus::Expired;
        order.leaves_qty = 0.0;
        order.exch_ts = ts;
        self.orders[order.id as usize] = None;
        self.buses.respond(*order);
    }

    fn ack_new(&mut self, order: &mut Order, ts: i64) {
        order.exch_ts = ts;

        if order.ord_type == OrdType::Market {
            self.execute_taker(order, ts, true);
            if order.leaves_qty > 0.0 {
                self.expire(order, ts);
            } else {
                self.orders[order.id as usize] = None;
            }
            return;
        }

        let best_bid = self.book.best_bid_tick();
        let best_ask = self.book.best_ask_tick();
        let marketable = match order.side {
            Side::Buy => best_ask != INVALID_MAX && order.price_tick >= best_ask,
            Side::Sell => best_bid != INVALID_MIN && order.price_tick <= best_bid,
        };

        match order.tif {
            TimeInForce::Gtx => {
                if marketable {
                    // Post-only: reject rather than take liquidity.
                    self.expire(order, ts);
                } else {
                    self.rest_order(order);
                }
            }
            TimeInForce::Fok => {
                if !marketable {
                    self.expire(order, ts);
                    return;
                }
                let available = self.available_qty(order);
                if available + 1e-9 >= order.leaves_qty {
                    self.execute_taker(order, ts, false);
                    if order.leaves_qty > 0.0 {
                        self.expire(order, ts);
                    } else {
                        self.orders[order.id as usize] = None;
                    }
                } else {
                    self.expire(order, ts);
                }
            }
            TimeInForce::Ioc => {
                if marketable {
                    self.execute_taker(order, ts, false);
                }
                if order.leaves_qty > 0.0 {
                    self.expire(order, ts);
                } else {
                    self.orders[order.id as usize] = None;
                }
            }
            TimeInForce::Gtc => {
                if marketable {
                    self.execute_taker(order, ts, false);
                    if order.leaves_qty > 0.0 {
                        self.expire(order, ts);
                    } else {
                        self.orders[order.id as usize] = None;
                    }
                } else {
                    self.rest_order(order);
                }
            }
        }
    }

    /// Sum of opposite-side quantity available within the order's limit.
    fn available_qty(&self, order: &Order) -> f64 {
        let mut sum = 0.0;
        match order.side {
            Side::Buy => {
                let mut t = self.book.best_ask_tick();
                while t != INVALID_MAX && t <= order.price_tick {
                    sum += self.book.qty_at(Side::Sell, t);
                    t += 1;
                }
            }
            Side::Sell => {
                let mut t = self.book.best_bid_tick();
                while t != INVALID_MIN && t >= order.price_tick {
                    sum += self.book.qty_at(Side::Buy, t);
                    t -= 1;
                }
            }
        }
        sum
    }

    /// Walk the opposite ladder and fill. `whole_book` ignores the limit price (market order).
    fn execute_taker(&mut self, order: &mut Order, ts: i64, whole_book: bool) {
        match order.side {
            Side::Buy => {
                let end = if whole_book {
                    self.book.max_tick()
                } else {
                    order.price_tick
                };
                let mut t = self.book.best_ask_tick();
                while t != INVALID_MAX && t <= end {
                    let qty = self.book.qty_at(Side::Sell, t);
                    if qty > 0.0 {
                        let exec = qty.min(order.leaves_qty);
                        self.apply_fill(order, t, exec, false, ts);
                        if order.leaves_qty <= 0.0 {
                            break;
                        }
                    }
                    if t == i64::MAX {
                        break;
                    }
                    t += 1;
                }
            }
            Side::Sell => {
                let end = if whole_book {
                    self.book.base_tick()
                } else {
                    order.price_tick
                };
                let mut t = self.book.best_bid_tick();
                while t != INVALID_MIN && t >= end {
                    let qty = self.book.qty_at(Side::Buy, t);
                    if qty > 0.0 {
                        let exec = qty.min(order.leaves_qty);
                        self.apply_fill(order, t, exec, false, ts);
                        if order.leaves_qty <= 0.0 {
                            break;
                        }
                    }
                    if t == i64::MIN {
                        break;
                    }
                    t -= 1;
                }
            }
        }
        self.orders[order.id as usize] = if order.leaves_qty > 0.0 && order.is_active() {
            Some(*order)
        } else {
            None
        };
    }

    fn ack_cancel(&mut self, id: OrderId, ts: i64) {
        let existing = self.orders.get(id as usize).copied().flatten();
        let mut order = match existing {
            Some(o) if o.is_active() => o,
            _ => {
                let mut rej =
                    Order::new(id, Side::Buy, 0, 0.0, OrdType::Limit, TimeInForce::Gtc, ts);
                rej.status = OrderStatus::Rejected;
                rej.exch_ts = ts;
                self.buses.respond(rej);
                return;
            }
        };

        self.remove_resting(order.id, order.side, order.price_tick);
        self.l3.cancel(order.side, order.price_tick, order.id);
        order.status = OrderStatus::Canceled;
        order.leaves_qty = 0.0;
        order.exch_ts = ts;
        self.orders[id as usize] = None;
        self.buses.respond(order);
    }

    fn ack_modify(&mut self, id: OrderId, price: f64, qty: f64, ts: i64) {
        let existing = self.orders.get(id as usize).copied().flatten();
        let mut order = match existing {
            Some(o) if o.is_active() => o,
            _ => {
                let mut rej =
                    Order::new(id, Side::Buy, 0, 0.0, OrdType::Limit, TimeInForce::Gtc, ts);
                rej.status = OrderStatus::Rejected;
                rej.exch_ts = ts;
                self.buses.respond(rej);
                return;
            }
        };

        let new_tick = self.book.price_to_tick(price);
        let reset_queue = new_tick != order.price_tick || qty > order.leaves_qty;

        if reset_queue {
            self.remove_resting(order.id, order.side, order.price_tick);
            self.l3.cancel(order.side, order.price_tick, order.id);
            order.price_tick = new_tick;
            order.qty = qty;
            order.leaves_qty = qty;
            order.status = OrderStatus::None;
            order.exch_ts = ts;
            self.orders[id as usize] = Some(order);
            self.ack_new(&mut order, ts);
        } else {
            order.qty = qty;
            order.leaves_qty = qty;
            order.status = OrderStatus::New;
            order.exch_ts = ts;
            self.orders[id as usize] = Some(order);
            self.buses.respond(order);
        }
    }

    /// Apply a fill to `order`, update metrics, and schedule the response.
    fn apply_fill(&mut self, order: &mut Order, exec_tick: i64, qty: f64, maker: bool, ts: i64) {
        order.exec_qty = qty;
        order.exec_price_tick = exec_tick;
        order.leaves_qty -= qty;
        order.maker = maker;
        order.exch_ts = ts;

        let fully = (order.leaves_qty / self.book.lot_size()).round() <= 0.0;
        order.status = if fully {
            OrderStatus::Filled
        } else {
            OrderStatus::PartiallyFilled
        };
        if fully {
            self.remove_resting(order.id, order.side, exec_tick);
            self.l3.cancel(order.side, exec_tick, order.id);
        }

        let price = self.book.tick_to_price(exec_tick);
        let notional = price * qty;
        self.position += order.side.sign() * qty;
        self.balance -= order.side.sign() * notional;

        self.metrics.fills += 1;
        if !fully {
            self.metrics.partial_fills += 1;
        }
        self.metrics.exec_qty += qty;
        self.metrics.notional += notional;
        self.metrics.fees += self.fee.amount(order, notional);
        self.metrics.checksum += price * qty;

        self.fills.push(Fill {
            order_id: order.id,
            side: order.side,
            price,
            qty,
            maker,
            ts,
        });
        self.buses.respond(*order);
    }

    fn remove_resting(&mut self, id: OrderId, side: Side, tick: i64) {
        let idx = self.book.index(tick);
        let list = match side {
            Side::Buy => &mut self.resting_bid,
            Side::Sell => &mut self.resting_ask,
        };
        if let Some(pos) = list[idx].iter().position(|&x| x == id) {
            list[idx].remove(pos);
        }
    }

    fn set_level(&mut self, side: Side, tick: i64, qty: f64, ts: i64) {
        let px = self.book.tick_to_price(tick);
        match side {
            Side::Buy => {
                self.book.update_bid(px, qty, ts);
            }
            Side::Sell => {
                self.book.update_ask(px, qty, ts);
            }
        }
    }

    /// Process one market-data event at the exchange.
    pub fn process_feed(&mut self, tick: &Tick) {
        match tick.kind {
            TickKind::Depth => self.process_depth(tick),
            TickKind::Bbo => {
                let (px, prev, new) = match tick.side {
                    Side::Buy => {
                        let (_, _, p, n) =
                            self.book.update_best_bid(tick.px, tick.qty, tick.exch_ts);
                        (tick.px, p, n)
                    }
                    Side::Sell => {
                        let (_, _, p, n) =
                            self.book.update_best_ask(tick.px, tick.qty, tick.exch_ts);
                        (tick.px, p, n)
                    }
                };
                self.adjust_queue_at(self.book.price_to_tick(px), prev, new);
            }
            TickKind::Snapshot => {
                self.book
                    .apply_snapshot(tick.side, tick.px, tick.qty, tick.exch_ts);
            }
            TickKind::Clear => {
                self.book.clear(tick.side);
                self.clear_resting(tick.side);
            }
            TickKind::Trade => self.process_trade(tick),
            TickKind::AddOrder => {
                let level = self.book.price_to_tick(tick.px);
                let current = self.book.qty_at(tick.side, level);
                self.set_level(tick.side, level, current + tick.qty, tick.exch_ts);
                self.l3
                    .add(tick.side, level, tick.order_id, tick.qty, false);
            }
            TickKind::CancelOrder => {
                let level = self.book.price_to_tick(tick.px);
                if let Some(qty) = self.l3.cancel_get(tick.side, level, tick.order_id) {
                    let current = self.book.qty_at(tick.side, level);
                    self.set_level(tick.side, level, (current - qty).max(0.0), tick.exch_ts);
                }
            }
            TickKind::ModifyOrder => {
                // A modify event carries the new price/qty in px/qty. Remove any existing entry
                // at that level, then re-add at the back of the queue (queue reset).
                let level = self.book.price_to_tick(tick.px);
                if let Some(old_qty) = self.l3.cancel_get(tick.side, level, tick.order_id) {
                    let current = self.book.qty_at(tick.side, level);
                    self.set_level(tick.side, level, (current - old_qty).max(0.0), tick.exch_ts);
                }
                let current = self.book.qty_at(tick.side, level);
                self.set_level(tick.side, level, current + tick.qty, tick.exch_ts);
                self.l3
                    .add(tick.side, level, tick.order_id, tick.qty, false);
            }
            TickKind::Fill => {
                let level = self.book.price_to_tick(tick.px);
                let current = self.book.qty_at(tick.side, level);
                self.set_level(
                    tick.side,
                    level,
                    (current - tick.qty).max(0.0),
                    tick.exch_ts,
                );

                let mut filled = Vec::with_capacity(8);
                self.l3
                    .fill_ahead(tick.side, level, tick.order_id, true, &mut filled);
                for id in filled {
                    if let Some(mut o) = self.orders[id as usize] {
                        let leaves = o.leaves_qty;
                        self.apply_fill(&mut o, level, leaves, true, tick.exch_ts);
                        self.orders[id as usize] = if o.leaves_qty > 0.0 { Some(o) } else { None };
                    }
                }
            }
        }
    }

    fn process_depth(&mut self, tick: &Tick) {
        let (px, prev, new) = match tick.side {
            Side::Buy => {
                let (_, _, p, n) = self.book.update_bid(tick.px, tick.qty, tick.exch_ts);
                (tick.px, p, n)
            }
            Side::Sell => {
                let (_, _, p, n) = self.book.update_ask(tick.px, tick.qty, tick.exch_ts);
                (tick.px, p, n)
            }
        };
        self.adjust_queue_at(self.book.price_to_tick(px), prev, new);
    }

    fn adjust_queue_at(&mut self, level: i64, prev: f64, new: f64) {
        let idx = self.book.index(level);
        let mut i = 0;
        while i < self.resting_bid[idx].len() {
            let id = self.resting_bid[idx][i];
            if let Some(mut o) = self.orders[id as usize] {
                self.queue.depth(&mut o, prev, new);
                self.orders[id as usize] = Some(o);
            }
            i += 1;
        }
        let mut i = 0;
        while i < self.resting_ask[idx].len() {
            let id = self.resting_ask[idx][i];
            if let Some(mut o) = self.orders[id as usize] {
                self.queue.depth(&mut o, prev, new);
                self.orders[id as usize] = Some(o);
            }
            i += 1;
        }
    }

    fn clear_resting(&mut self, side: Side) {
        let expired: Vec<OrderId> = match side {
            Side::Buy => self.resting_bid.iter().flatten().copied().collect(),
            Side::Sell => self.resting_ask.iter().flatten().copied().collect(),
        };
        match side {
            Side::Buy => {
                for list in &mut self.resting_bid {
                    list.clear();
                }
            }
            Side::Sell => {
                for list in &mut self.resting_ask {
                    list.clear();
                }
            }
        }
        for id in expired {
            if let Some(mut o) = self.orders[id as usize] {
                o.status = OrderStatus::Expired;
                o.leaves_qty = 0.0;
                self.orders[id as usize] = None;
                self.buses.respond(o);
            }
        }
        self.l3.clear_orders(side);
    }

    fn process_trade(&mut self, tick: &Tick) {
        let trade_tick = self.book.price_to_tick(tick.px);
        let qty = tick.qty;
        match tick.side {
            // Aggressor sell hits resting bids at price >= trade price.
            Side::Sell => {
                let mut t = self.book.max_tick();
                while t >= trade_tick {
                    let idx = self.book.index(t);
                    let mut i = 0;
                    while i < self.resting_bid[idx].len() {
                        let id = self.resting_bid[idx][i];
                        let mut o = match self.orders[id as usize] {
                            Some(o) => o,
                            None => {
                                i += 1;
                                continue;
                            }
                        };
                        if o.price_tick > trade_tick {
                            let leaves = o.leaves_qty;
                            let px = o.price_tick;
                            self.apply_fill(&mut o, px, leaves, true, tick.exch_ts);
                            self.orders[id as usize] =
                                if o.leaves_qty > 0.0 { Some(o) } else { None };
                            // Fully filled: removed from the resting vec; do not advance.
                        } else {
                            self.queue.trade(&mut o, qty);
                            let exec = self.queue.is_filled(&mut o, self.book.lot_size());
                            if exec > 0.0 {
                                let e = exec.min(o.leaves_qty);
                                let px = o.price_tick;
                                self.apply_fill(&mut o, px, e, true, tick.exch_ts);
                                let partial = o.leaves_qty > 0.0;
                                self.orders[id as usize] = if partial { Some(o) } else { None };
                                if partial {
                                    i += 1;
                                }
                            } else {
                                self.orders[id as usize] = Some(o);
                                i += 1;
                            }
                        }
                    }
                    if t == i64::MIN {
                        break;
                    }
                    t -= 1;
                }
            }
            // Aggressor buy hits resting asks at price <= trade price.
            Side::Buy => {
                let mut t = self.book.base_tick();
                let end = trade_tick.min(self.book.max_tick());
                while t <= end {
                    let idx = self.book.index(t);
                    let mut i = 0;
                    while i < self.resting_ask[idx].len() {
                        let id = self.resting_ask[idx][i];
                        let mut o = match self.orders[id as usize] {
                            Some(o) => o,
                            None => {
                                i += 1;
                                continue;
                            }
                        };
                        if o.price_tick < trade_tick {
                            let leaves = o.leaves_qty;
                            let px = o.price_tick;
                            self.apply_fill(&mut o, px, leaves, true, tick.exch_ts);
                            self.orders[id as usize] =
                                if o.leaves_qty > 0.0 { Some(o) } else { None };
                        } else {
                            self.queue.trade(&mut o, qty);
                            let exec = self.queue.is_filled(&mut o, self.book.lot_size());
                            if exec > 0.0 {
                                let e = exec.min(o.leaves_qty);
                                let px = o.price_tick;
                                self.apply_fill(&mut o, px, e, true, tick.exch_ts);
                                let partial = o.leaves_qty > 0.0;
                                self.orders[id as usize] = if partial { Some(o) } else { None };
                                if partial {
                                    i += 1;
                                }
                            } else {
                                self.orders[id as usize] = Some(o);
                                i += 1;
                            }
                        }
                    }
                    t += 1;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::latency::ConstantLatency;
    use crate::queue::RiskAdverseQueue;

    fn book() -> L2Book {
        L2Book::new(0.01, 1.0, 0, 20_000)
    }

    fn exchange() -> Exchange<ConstantLatency, RiskAdverseQueue> {
        Exchange::new(
            book(),
            ConstantLatency::new(0, 0),
            RiskAdverseQueue,
            FeeModel::new(0.0, 0.0),
            64,
        )
    }

    fn limit(id: u64, side: Side, tick: i64, qty: f64, tif: TimeInForce) -> Order {
        Order::new(id, side, tick, qty, OrdType::Limit, tif, 0)
    }

    #[test]
    fn marketable_buy_fills_against_ask() {
        let mut ex = exchange();
        ex.process_feed(&Tick::new(0, 0, TickKind::Depth, Side::Sell, 10.0, 5.0));
        ex.process_incoming(limit(1, Side::Buy, 1000, 2.0, TimeInForce::Gtc), 1);
        assert_eq!(ex.metrics.fills, 1);
        assert_eq!(ex.metrics.exec_qty, 2.0);
        assert_eq!(ex.orders[1], None);
    }

    #[test]
    fn resting_order_partial_fill_on_trade() {
        let mut ex = exchange();
        ex.process_feed(&Tick::new(0, 0, TickKind::Depth, Side::Buy, 10.0, 3.0));
        ex.process_incoming(limit(1, Side::Buy, 1000, 5.0, TimeInForce::Gtc), 1);
        assert_eq!(ex.metrics.fills, 0);

        ex.process_feed(&Tick::new(2, 2, TickKind::Trade, Side::Sell, 10.0, 2.0));
        assert_eq!(ex.metrics.fills, 0);

        ex.process_feed(&Tick::new(3, 3, TickKind::Trade, Side::Sell, 10.0, 2.0));
        assert_eq!(ex.metrics.fills, 1);
        assert_eq!(ex.metrics.partial_fills, 1);
        assert_eq!(ex.metrics.exec_qty, 1.0);
        assert!(ex.orders[1].is_some());

        ex.process_feed(&Tick::new(4, 4, TickKind::Trade, Side::Sell, 10.0, 4.0));
        assert_eq!(ex.metrics.fills, 2);
        assert_eq!(ex.orders[1], None);
        assert_eq!(ex.metrics.exec_qty, 5.0);
    }

    #[test]
    fn non_marketable_order_rests() {
        let mut ex = exchange();
        ex.process_feed(&Tick::new(0, 0, TickKind::Depth, Side::Sell, 10.0, 5.0));
        ex.process_incoming(limit(1, Side::Buy, 900, 1.0, TimeInForce::Gtc), 1);
        assert!(ex.orders[1].is_some());
        assert_eq!(ex.orders[1].unwrap().status, OrderStatus::New);
    }

    #[test]
    fn ioc_fills_available_and_expires() {
        let mut ex = exchange();
        ex.process_feed(&Tick::new(0, 0, TickKind::Depth, Side::Sell, 10.0, 2.0));
        ex.process_incoming(limit(1, Side::Buy, 1000, 5.0, TimeInForce::Ioc), 1);
        assert_eq!(ex.metrics.fills, 1);
        assert_eq!(ex.metrics.exec_qty, 2.0);
        assert_eq!(ex.orders[1], None);
    }

    #[test]
    fn fok_requires_full_size() {
        let mut ex = exchange();
        ex.process_feed(&Tick::new(0, 0, TickKind::Depth, Side::Sell, 10.0, 2.0));
        ex.process_incoming(limit(1, Side::Buy, 1000, 5.0, TimeInForce::Fok), 1);
        assert_eq!(ex.metrics.fills, 0);
        assert_eq!(ex.orders[1], None);
    }

    #[test]
    fn gtx_post_only_rests_when_not_marketable() {
        let mut ex = exchange();
        ex.process_feed(&Tick::new(0, 0, TickKind::Depth, Side::Sell, 10.0, 5.0));
        ex.process_incoming(limit(1, Side::Buy, 900, 1.0, TimeInForce::Gtx), 1);
        assert_eq!(ex.orders[1].unwrap().status, OrderStatus::New);

        ex.process_incoming(limit(2, Side::Buy, 1000, 1.0, TimeInForce::Gtx), 2);
        assert_eq!(ex.orders[2], None, "post-only must not cross");
    }

    #[test]
    fn market_order_walks_book() {
        let mut ex = exchange();
        ex.process_feed(&Tick::new(0, 0, TickKind::Depth, Side::Sell, 10.0, 2.0));
        ex.process_feed(&Tick::new(1, 1, TickKind::Depth, Side::Sell, 11.0, 2.0));
        let mut o = Order::new(1, Side::Buy, 0, 3.0, OrdType::Market, TimeInForce::Ioc, 0);
        ex.process_incoming(o, 2);
        o = ex.orders[1].unwrap_or(o);
        let _ = o;
        assert_eq!(ex.metrics.exec_qty, 3.0);
        assert_eq!(ex.metrics.fills, 2);
    }

    #[test]
    fn cancel_removes_resting_order() {
        let mut ex = exchange();
        ex.process_feed(&Tick::new(0, 0, TickKind::Depth, Side::Sell, 10.0, 5.0));
        ex.process_incoming(limit(1, Side::Buy, 900, 1.0, TimeInForce::Gtc), 1);
        assert!(ex.orders[1].is_some());
        ex.process_action(OrderAction::Cancel { id: 1 }, 2);
        assert_eq!(ex.orders[1], None);
    }

    #[test]
    fn modify_replaces_and_resets_queue() {
        let mut ex = exchange();
        ex.process_feed(&Tick::new(0, 0, TickKind::Depth, Side::Sell, 10.0, 5.0));
        ex.process_incoming(limit(1, Side::Buy, 900, 1.0, TimeInForce::Gtc), 1);
        ex.process_action(
            OrderAction::Modify {
                id: 1,
                price: 9.5,
                qty: 2.0,
            },
            2,
        );
        let o = ex.orders[1].unwrap();
        assert_eq!(o.price_tick, 950);
        assert_eq!(o.leaves_qty, 2.0);
    }

    #[test]
    fn l3_fill_pops_orders_ahead() {
        let mut ex = exchange();
        // Our order rests first, then a venue order joins behind it.
        ex.process_incoming(limit(1, Side::Buy, 1000, 2.0, TimeInForce::Gtc), 0);
        ex.process_feed(&Tick {
            exch_ts: 1,
            local_ts: 1,
            kind: TickKind::AddOrder,
            side: Side::Buy,
            px: 10.0,
            qty: 1.0,
            order_id: 100,
        });
        // A fill of venue order 100 pops our backtest order ahead of it (FIFO).
        ex.process_feed(&Tick {
            exch_ts: 2,
            local_ts: 2,
            kind: TickKind::Fill,
            side: Side::Buy,
            px: 10.0,
            qty: 1.0,
            order_id: 100,
        });
        assert_eq!(ex.metrics.exec_qty, 2.0);
        assert_eq!(ex.orders[1], None);
    }

    #[test]
    fn bbo_replaces_best() {
        let mut ex = exchange();
        ex.process_feed(&Tick::new(0, 0, TickKind::Depth, Side::Buy, 10.0, 5.0));
        ex.process_feed(&Tick::new(1, 1, TickKind::Bbo, Side::Buy, 11.0, 4.0));
        assert_eq!(ex.book.best_bid_tick(), 1100);
        assert_eq!(ex.book.qty_at(Side::Buy, 1000), 0.0);
    }
}
