//! Core value types for the A1 LOB / tick replay simulator.
//!
//! Everything here is `Copy` / POD so it can live in preallocated arenas and ring buffers without
//! per-tick heap allocation.

/// Order identifier (sequential, dense; used as an index into the order arena).
pub type OrderId = u64;

/// Sentinel for "no bid".
pub const INVALID_MIN: i64 = i64::MIN;
/// Sentinel for "no ask".
pub const INVALID_MAX: i64 = i64::MAX;

/// Buy or sell side.
#[derive(Copy, Clone, PartialEq, Eq, Debug)]
pub enum Side {
    Buy,
    Sell,
}

impl Side {
    /// +1 for buy, -1 for sell (matches upstream `AsRef<f64>` for `Side`).
    #[inline]
    pub fn sign(self) -> f64 {
        match self {
            Side::Buy => 1.0,
            Side::Sell => -1.0,
        }
    }

    /// The opposite side.
    #[inline]
    pub fn opposite(self) -> Side {
        match self {
            Side::Buy => Side::Sell,
            Side::Sell => Side::Buy,
        }
    }
}

/// Order / request status.
#[derive(Copy, Clone, PartialEq, Eq, Debug)]
pub enum OrderStatus {
    None,
    New,
    PartiallyFilled,
    Filled,
    Canceled,
    Rejected,
    Expired,
}

/// Time in force (only `Gtc` is used by the benchmark path).
#[derive(Copy, Clone, PartialEq, Eq, Debug)]
pub enum TimeInForce {
    Gtc,
    Ioc,
    Fok,
    Gtx,
}

/// Order type.
#[derive(Copy, Clone, PartialEq, Eq, Debug)]
pub enum OrdType {
    Limit,
    Market,
}

/// Feed event kind.
#[derive(Copy, Clone, PartialEq, Eq, Debug)]
pub enum TickKind {
    /// L2 price-level quantity update.
    Depth,
    /// Top-of-book (L1) update.
    Bbo,
    /// Full or partial book snapshot.
    Snapshot,
    /// Clear one side (or both, using `Side::Buy` + `Side::Sell`).
    Clear,
    /// Aggressive trade; `side` is the aggressor side.
    Trade,
    /// L3 order add.
    AddOrder,
    /// L3 order cancel.
    CancelOrder,
    /// L3 order modify.
    ModifyOrder,
    /// L3 order fill (the resting venue order `order_id` was executed).
    Fill,
}

/// A single market-data event.
///
/// `exch_ts` is when the venue produced it; `local_ts` is when the strategy receives it. The
/// difference is the feed latency.
#[derive(Copy, Clone, Debug)]
pub struct Tick {
    pub exch_ts: i64,
    pub local_ts: i64,
    pub kind: TickKind,
    pub side: Side,
    pub px: f64,
    pub qty: f64,
    pub order_id: OrderId,
}

impl Tick {
    /// Convenience constructor for L2 depth/trade events.
    #[inline]
    pub fn new(exch_ts: i64, local_ts: i64, kind: TickKind, side: Side, px: f64, qty: f64) -> Self {
        Self {
            exch_ts,
            local_ts,
            kind,
            side,
            px,
            qty,
            order_id: 0,
        }
    }
}

/// A resting/working order plus the queue-model scratch state.
///
/// Kept `Copy` so the exchange can move it in/out of the order arena without allocation.
#[derive(Copy, Clone, PartialEq, Debug)]
pub struct Order {
    pub id: OrderId,
    pub side: Side,
    pub price_tick: i64,
    pub qty: f64,
    pub leaves_qty: f64,
    pub exec_qty: f64,
    pub exec_price_tick: i64,
    pub status: OrderStatus,
    pub ord_type: OrdType,
    pub tif: TimeInForce,
    pub local_ts: i64,
    pub exch_ts: i64,
    pub maker: bool,
    /// Quantity ahead of this order in the FIFO queue (L2 queue-position model).
    pub front_q: f64,
    /// Cumulative traded quantity at this level since the order was placed.
    pub cum_trade: f64,
}

impl Order {
    /// Create a new order in `OrderStatus::None`.
    #[inline]
    pub fn new(
        id: OrderId,
        side: Side,
        price_tick: i64,
        qty: f64,
        ord_type: OrdType,
        tif: TimeInForce,
        local_ts: i64,
    ) -> Self {
        Self {
            id,
            side,
            price_tick,
            qty,
            leaves_qty: qty,
            exec_qty: 0.0,
            exec_price_tick: 0,
            status: OrderStatus::None,
            ord_type,
            tif,
            local_ts,
            exch_ts: 0,
            maker: false,
            front_q: 0.0,
            cum_trade: 0.0,
        }
    }

    /// True while the order is still live on the book.
    #[inline]
    pub fn is_active(&self) -> bool {
        matches!(self.status, OrderStatus::New | OrderStatus::PartiallyFilled)
    }
}

/// A strategy-issued order request.
#[derive(Copy, Clone, Debug)]
pub struct OrderRequest {
    pub id: OrderId,
    pub side: Side,
    pub price: f64,
    pub qty: f64,
    pub ord_type: OrdType,
    pub tif: TimeInForce,
}

impl OrderRequest {
    /// New limit request.
    #[inline]
    pub fn limit(id: OrderId, side: Side, price: f64, qty: f64) -> Self {
        Self {
            id,
            side,
            price,
            qty,
            ord_type: OrdType::Limit,
            tif: TimeInForce::Gtc,
        }
    }

    /// New market request.
    #[inline]
    pub fn market(id: OrderId, side: Side, qty: f64) -> Self {
        Self {
            id,
            side,
            price: 0.0,
            qty,
            ord_type: OrdType::Market,
            tif: TimeInForce::Ioc,
        }
    }
}

/// A strategy-issued action: new order, cancel, or modify.
#[derive(Copy, Clone, Debug)]
pub enum OrderAction {
    New(OrderRequest),
    Cancel { id: OrderId },
    Modify { id: OrderId, price: f64, qty: f64 },
}

/// A completed execution, used for metrics / audit.
#[derive(Copy, Clone, Debug)]
pub struct Fill {
    pub order_id: OrderId,
    pub side: Side,
    pub price: f64,
    pub qty: f64,
    pub maker: bool,
    pub ts: i64,
}
