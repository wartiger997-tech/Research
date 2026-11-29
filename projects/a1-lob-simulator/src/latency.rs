//! Order-entry / order-response latency and preallocated transport queues.
//!
//! Mirrors upstream `LatencyModel` + `OrderBus` / `LocalToExch` / `ExchToLocal`, but uses a fixed
//! ring buffer instead of `VecDeque` so the hot path never allocates.

use crate::types::{Order, OrderAction};

/// Returns the one-way latency for an order at a given local timestamp.
pub trait LatencyModel {
    /// Local -> exchange latency (ns).
    fn entry(&self, timestamp: i64) -> i64;
    /// Exchange -> local latency (ns).
    fn response(&self, timestamp: i64) -> i64;
}

/// Constant one-way latencies.
#[derive(Copy, Clone, Debug)]
pub struct ConstantLatency {
    pub entry_ns: i64,
    pub response_ns: i64,
}

impl ConstantLatency {
    #[inline]
    pub fn new(entry_ns: i64, response_ns: i64) -> Self {
        Self {
            entry_ns,
            response_ns,
        }
    }
}

impl LatencyModel for ConstantLatency {
    #[inline]
    fn entry(&self, _timestamp: i64) -> i64 {
        self.entry_ns
    }

    #[inline]
    fn response(&self, _timestamp: i64) -> i64 {
        self.response_ns
    }
}

/// One row of historical order-latency data (upstream `OrderLatencyRow`).
#[derive(Copy, Clone, Debug)]
pub struct LatencyPoint {
    pub req_ts: i64,
    pub exch_ts: i64,
    pub resp_ts: i64,
}

/// Latency model that linearly interpolates historical order-latency points.
///
/// Mirrors upstream `IntpOrderLatency` without the npy reader.
#[derive(Clone, Debug)]
pub struct IntpLatency {
    points: Vec<LatencyPoint>,
}

impl IntpLatency {
    /// Build from `(req_ts, exch_ts, resp_ts)` rows, sorted by `req_ts`.
    pub fn new(mut points: Vec<LatencyPoint>) -> Self {
        points.sort_by_key(|p| p.req_ts);
        Self { points }
    }

    fn interp(&self, ts: i64, exch: bool) -> i64 {
        if self.points.is_empty() {
            return 0;
        }
        let first = &self.points[0];
        if ts < first.req_ts {
            return if exch {
                first.exch_ts - first.req_ts
            } else {
                first.resp_ts - first.exch_ts
            };
        }
        for w in self.points.windows(2) {
            let (a, b) = (w[0], w[1]);
            if a.req_ts <= ts && ts < b.req_ts {
                let span = (b.req_ts - a.req_ts) as f64;
                let frac = if span > 0.0 {
                    (ts - a.req_ts) as f64 / span
                } else {
                    0.0
                };
                let (a_val, b_val) = if exch {
                    (a.exch_ts - a.req_ts, b.exch_ts - b.req_ts)
                } else {
                    (a.resp_ts - a.exch_ts, b.resp_ts - b.exch_ts)
                };
                return (a_val as f64 + frac * (b_val - a_val) as f64) as i64;
            }
        }
        let last = self.points.last().unwrap();
        if exch {
            last.exch_ts - last.req_ts
        } else {
            last.resp_ts - last.exch_ts
        }
    }
}

impl LatencyModel for IntpLatency {
    #[inline]
    fn entry(&self, timestamp: i64) -> i64 {
        self.interp(timestamp, true)
    }

    #[inline]
    fn response(&self, timestamp: i64) -> i64 {
        self.interp(timestamp, false)
    }
}

/// Fixed-capacity FIFO of `(Order, due_timestamp)`.
///
/// The ring never grows: pushing into a full ring overwrites the oldest entry (the caller is
/// expected to size it generously). Timestamps are assumed non-decreasing, matching upstream's
/// `OrderBus::append` monotonic clamp.
#[derive(Clone, Debug)]
pub struct OrderRing {
    slots: Vec<Option<(Order, i64)>>,
    head: usize,
    len: usize,
}

impl OrderRing {
    /// Allocate a ring with `capacity` slots.
    pub fn with_capacity(capacity: usize) -> Self {
        assert!(capacity > 0, "capacity must be > 0");
        Self {
            slots: vec![None; capacity],
            head: 0,
            len: 0,
        }
    }

    #[inline]
    pub fn len(&self) -> usize {
        self.len
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Append an order due at `timestamp`.
    #[inline]
    pub fn push(&mut self, order: Order, timestamp: i64) {
        if self.len == self.slots.len() {
            // Overwrite the oldest entry.
            self.head = (self.head + 1) % self.slots.len();
            self.len -= 1;
        }
        let tail = (self.head + self.len) % self.slots.len();
        self.slots[tail] = Some((order, timestamp));
        self.len += 1;
    }

    /// Timestamp of the head entry, if any.
    #[inline]
    pub fn earliest_timestamp(&self) -> Option<i64> {
        self.slots[self.head].map(|(_, ts)| ts)
    }

    /// Pop the head entry.
    #[inline]
    pub fn pop(&mut self) -> Option<(Order, i64)> {
        let out = self.slots[self.head].take();
        if out.is_some() {
            self.head = (self.head + 1) % self.slots.len();
            self.len -= 1;
        }
        out
    }
}

/// Fixed-capacity FIFO of `(OrderAction, due_timestamp)` for cancel/modify requests.
#[derive(Clone, Debug)]
pub struct ActionRing {
    slots: Vec<Option<(OrderAction, i64)>>,
    head: usize,
    len: usize,
}

impl ActionRing {
    pub fn with_capacity(capacity: usize) -> Self {
        assert!(capacity > 0, "capacity must be > 0");
        Self {
            slots: vec![None; capacity],
            head: 0,
            len: 0,
        }
    }

    #[inline]
    pub fn push(&mut self, action: OrderAction, timestamp: i64) {
        if self.len == self.slots.len() {
            self.head = (self.head + 1) % self.slots.len();
            self.len -= 1;
        }
        let tail = (self.head + self.len) % self.slots.len();
        self.slots[tail] = Some((action, timestamp));
        self.len += 1;
    }

    #[inline]
    pub fn earliest_timestamp(&self) -> Option<i64> {
        self.slots[self.head].map(|(_, ts)| ts)
    }

    #[inline]
    pub fn pop(&mut self) -> Option<(OrderAction, i64)> {
        let out = self.slots[self.head].take();
        if out.is_some() {
            self.head = (self.head + 1) % self.slots.len();
            self.len -= 1;
        }
        out
    }
}

/// Bidirectional order transport with latency.
pub struct OrderBuses<L: LatencyModel> {
    /// Local -> exchange.
    pub to_exch: OrderRing,
    /// Exchange -> local.
    pub to_local: OrderRing,
    /// Local -> exchange cancel/modify actions.
    pub to_exch_actions: ActionRing,
    latency: L,
}

impl<L: LatencyModel> OrderBuses<L> {
    /// Create both rings with `capacity` slots and the given latency model.
    pub fn new(latency: L, capacity: usize) -> Self {
        Self {
            to_exch: OrderRing::with_capacity(capacity),
            to_local: OrderRing::with_capacity(capacity),
            to_exch_actions: ActionRing::with_capacity(capacity),
            latency,
        }
    }

    /// Schedule a new request from the local at `order.local_ts`.
    #[inline]
    pub fn request(&mut self, order: Order) {
        let due = order.local_ts + self.latency.entry(order.local_ts);
        self.to_exch.push(order, due);
    }

    /// Schedule an exchange response (ack or fill) for the local.
    #[inline]
    pub fn respond(&mut self, order: Order) {
        let due = order.exch_ts + self.latency.response(order.exch_ts);
        self.to_local.push(order, due);
    }

    /// Schedule a cancel/modify action with entry latency.
    #[inline]
    pub fn request_action(&mut self, action: OrderAction, local_ts: i64) {
        let due = local_ts + self.latency.entry(local_ts);
        self.to_exch_actions.push(action, due);
    }

    /// Earliest request due at the exchange.
    #[inline]
    pub fn earliest_recv_order_timestamp(&self) -> Option<i64> {
        self.to_exch.earliest_timestamp()
    }

    /// Earliest response due at the local.
    #[inline]
    pub fn earliest_send_order_timestamp(&self) -> Option<i64> {
        self.to_local.earliest_timestamp()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::{OrdType, OrderAction, Side, TimeInForce};

    fn order(id: u64, local_ts: i64) -> Order {
        Order::new(
            id,
            Side::Buy,
            1000,
            1.0,
            OrdType::Limit,
            TimeInForce::Gtc,
            local_ts,
        )
    }

    #[test]
    fn ring_fifo_and_wrap() {
        let mut ring = OrderRing::with_capacity(2);
        ring.push(order(1, 0), 10);
        ring.push(order(2, 0), 20);
        ring.push(order(3, 0), 30); // overwrites 1
        assert_eq!(ring.earliest_timestamp(), Some(20));
        assert_eq!(ring.pop().unwrap().0.id, 2);
        assert_eq!(ring.pop().unwrap().0.id, 3);
        assert!(ring.pop().is_none());
    }

    #[test]
    fn latency_buses_apply_offsets() {
        let mut buses = OrderBuses::new(ConstantLatency::new(5, 7), 8);
        buses.request(order(1, 100));
        assert_eq!(buses.earliest_recv_order_timestamp(), Some(105));

        let mut resp = order(1, 100);
        resp.exch_ts = 105;
        buses.respond(resp);
        assert_eq!(buses.earliest_send_order_timestamp(), Some(112));
    }

    #[test]
    fn interpolated_latency_is_monotonic() {
        let points = vec![
            LatencyPoint {
                req_ts: 0,
                exch_ts: 10,
                resp_ts: 20,
            },
            LatencyPoint {
                req_ts: 100,
                exch_ts: 130,
                resp_ts: 190,
            },
        ];
        let m = IntpLatency::new(points);
        assert_eq!(m.entry(0), 10);
        assert_eq!(m.entry(50), 20);
        assert_eq!(m.entry(100), 30);
        assert_eq!(m.response(0), 10);
        assert_eq!(m.response(100), 60);
    }

    #[test]
    fn action_ring_fifo() {
        let mut ring = ActionRing::with_capacity(2);
        ring.push(OrderAction::Cancel { id: 1 }, 10);
        ring.push(OrderAction::Cancel { id: 2 }, 20);
        assert_eq!(ring.earliest_timestamp(), Some(10));
        assert!(matches!(
            ring.pop(),
            Some((OrderAction::Cancel { id: 1 }, 10))
        ));
        assert!(matches!(
            ring.pop(),
            Some((OrderAction::Cancel { id: 2 }, 20))
        ));
        assert!(ring.pop().is_none());
    }
}
