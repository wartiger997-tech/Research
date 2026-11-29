# Reverse Engineering — `nkaz001/hftbacktest` (Rust core)

> Scope: read-only study of the upstream reference implementation, followed by a clean-room
> re-implementation in this crate. No upstream source is copied into `src/`.
>
> Upstream commit: shallow clone of `https://github.com/nkaz001/hftbacktest` (default branch,
> `--depth 1`) into `./.upstream_cache/hftbacktest`.
>
> Note on layout: the task refers to a `rust/` core. In this revision the Rust core lives in the
> `hftbacktest/` crate (`hftbacktest/src/...`); the Python bindings are under `py-hftbacktest/`.
> Paths below are relative to the repository root.

---

## 1. Repository / crate map

```
hftbacktest/
  src/
    lib.rs                     crate root, re-exports
    types.rs                   Event, Order, Side, Status, event-flag bitmasks
    depth/
      mod.rs                   MarketDepth / L2MarketDepth / L3MarketDepth / L1MarketDepth traits
      btreemarketdepth.rs      BTreeMap<i64, f64> per side
      hashmapmarketdepth.rs    HashMap<i64, f64> per side + best/last tracking
      roivectormarketdepth.rs  Vec<f64> over a fixed tick range (region of interest)
      fuse.rs                  fused HashMap variant
    backtest/
      mod.rs                   Backtest builder + discrete-event `goto` loop
      order.rs                 OrderBus / ExchToLocal / LocalToExch latency queues
      state.rs                 position / balance / fee / trade counters
      evs.rs                   event-set merge of local data, exch data, order buses
      data/                    npy/npz loaders, `FeedLatencyAdjustment`
      models/
        latency.rs             ConstantLatency, IntpOrderLatency
        queue.rs               RiskAdverseQueueModel, ProbQueueModel, L3FIFOQueueModel
        fee.rs                 maker/taker fee models
      proc/
        local.rs               local (strategy-side) processor
        partialfillexchange.rs exchange with partial fills (L2)
        nopartialfillexchange.rs exchange without partial fills (L2)
        l3_local.rs            L3 local processor
        l3_nopartialfillexchange.rs L3 exchange
```

The four depth implementations all satisfy the same traits, so the backtest engine is generic over
`MD: MarketDepth + L2MarketDepth` (or `+ L3MarketDepth`).

---

## 2. Event model (`types.rs`)

`Event` is a fixed 64-byte-aligned POD struct (`#[repr(C, align(64))]`):

```rust
pub struct Event {
    pub ev: u64,        // bit flags: side + event kind + EXCH/LOCAL
    pub exch_ts: i64,   // exchange timestamp (when it happened at the venue)
    pub local_ts: i64,   // local timestamp (when the strategy received it)
    pub px: f64,
    pub qty: f64,
    pub order_id: u64,  // only for L3 market-by-order
    pub ival: i64,
    pub fval: f64,
}
```

Flags are bit masks so `event.is(MASK)` is a single AND:

| flag | value | meaning |
|---|---|---|
| `BUY_EVENT` | `1<<29` | buy side |
| `SELL_EVENT` | `1<<28` | sell side |
| `DEPTH_EVENT` | `1` | L2 depth update |
| `TRADE_EVENT` | `2` | trade |
| `DEPTH_CLEAR_EVENT` | `3` | clear |
| `DEPTH_SNAPSHOT_EVENT` | `4` | snapshot |
| `ADD_ORDER_EVENT` | `10` | L3 add |
| `CANCEL_ORDER_EVENT` | `11` | L3 cancel |
| `MODIFY_ORDER_EVENT` | `12` | L3 modify |
| `FILL_EVENT` | `13` | L3 fill |
| `EXCH_EVENT` | `1<<31` | exchange-side stream |
| `LOCAL_EVENT` | `1<<30` | local-side stream |

Composite constants such as `EXCH_BID_DEPTH_EVENT = DEPTH_EVENT | BUY_EVENT | EXCH_EVENT` are
precomputed. The local and exchange processors each consume the same underlying file but filter by
`EXCH_EVENT` / `LOCAL_EVENT`.

`Order` is also POD-ish (`#[repr(C)]`, `Clone`) and carries both the request status (`req`) and the
exchange status (`status`), timestamps, price/qty in ticks and lots, and a type-erased `q` box used
by the queue model (`Box<dyn AnyClone + Send>`). In live mode `q` is `()`.

---

## 3. Level-2 Market-By-Price depth

### 3.1 Trait surface (`depth/mod.rs`)

```rust
trait MarketDepth {
    fn best_bid(&self) -> f64; fn best_ask(&self) -> f64;
    fn best_bid_tick(&self) -> i64; fn best_ask_tick(&self) -> i64;
    fn best_bid_qty(&self) -> f64; fn best_ask_qty(&self) -> f64;
    fn tick_size(&self) -> f64; fn lot_size(&self) -> f64;
    fn bid_qty_at_tick(&self, tick: i64) -> f64;
    fn ask_qty_at_tick(&self, tick: i64) -> f64;
}

trait L2MarketDepth {
    // returns (price_tick, prev_best_tick, new_best_tick, prev_qty, new_qty, timestamp)
    fn update_bid_depth(&mut self, px: f64, qty: f64, ts: i64) -> (i64,i64,i64,f64,f64,i64);
    fn update_ask_depth(&mut self, px: f64, qty: f64, ts: i64) -> (i64,i64,i64,f64,f64,i64);
    fn clear_depth(&mut self, side: Side, clear_upto_price: f64);
}
```

`INVALID_MIN = i64::MIN` and `INVALID_MAX = i64::MAX` are sentinels for "no bid"/"no ask".

### 3.2 Storage variants

* **`BTreeMarketDepth`** — `BTreeMap<i64, f64>` per side, keyed by price in ticks.
  * `update_bid_depth`: `price_tick = round(px / tick_size)`; capture `prev_best = last key`,
    `prev_qty = qty at prev_best`; if `round(qty/lot_size) == 0` remove the level, else insert /
    overwrite; `best_bid = last key` (or `INVALID_MIN`).
  * Ask is symmetric using `first key`.
  * `clear_depth` removes levels up to a price (or all).
  * Pros: simple, ordered. Cons: allocation per new price level; missing feeds can leave a stale
    best (documented in the source).

* **`HashMapMarketDepth`** — `HashMap<i64, f64>` per side plus cached `best_bid_tick`,
  `best_ask_tick`, `low_bid_tick`, `high_ask_tick`.
  * Tracks the latest best and refreshes it naturally when the best level disappears, which is more
    robust to missing depth feeds than the BTree version.
  * Helper scans `depth_below` / `depth_above` between cached bounds.

* **`ROIVectorMarketDepth`** — `Vec<f64>` covering `[roi_lb, roi_ub]` ticks.
  * Index = `tick - roi_lb`; `get_unchecked` in the scan loops.
  * O(1) updates, cache-friendly, zero allocation after construction. This is the model the
    clean-room implementation mirrors.

* **`FusedHashMapMarketDepth`** — fused variant of the HashMap depth (cache-line / layout tuned).

### 3.3 Update contract used by the exchange

`PartialFillExchange::process` (`backtest/proc/partialfillexchange.rs`):

```rust
let (price_tick, prev_best, best, prev_qty, new_qty, ts) =
    depth.update_bid_depth(ev.px, ev.qty, ev.exch_ts);
self.on_bid_qty_chg(price_tick, prev_qty, new_qty);       // adjust queue positions
if best > prev_best { self.on_best_bid_update(prev_best, best, ts)?; } // cross fills
```

So every depth event (a) updates the ladder, (b) adjusts the queue model for resting orders at that
price, and (c) if the best moved, fills resting orders that the new best crosses.

---

## 4. Level-3 Market-By-Order depth

### 4.1 Trait surface

```rust
trait L3MarketDepth: MarketDepth {
    type Error;
    fn add_buy_order(&mut self, id, px, qty, ts) -> Result<(i64,i64), Error>;
    fn add_sell_order(&mut self, id, px, qty, ts) -> Result<(i64,i64), Error>;
    fn delete_order(&mut self, id, ts) -> Result<(Side,i64,i64), Error>;
    fn modify_order(&mut self, id, px, qty, ts) -> Result<(Side,i64,i64), Error>;
    fn clear_orders(&mut self, side: Side);
    fn orders(&self) -> &HashMap<OrderId, L3Order>;
}
```

### 4.2 Storage

All L3 implementations keep:

* `orders: HashMap<OrderId, L3Order>` — the authoritative per-order state
  (`order_id`, `side`, `price_tick`, `qty`, `timestamp`).
* `bid_depth` / `ask_depth` — aggregated quantity per price tick (same structure as L2).
* `best_bid_tick` / `best_ask_tick`.

`add` inserts into `orders` and increments the aggregate level. `delete_order` removes from `orders`
and decrements the level. `modify_order` is delete+add (and may reset queue position). The aggregate
ladder is what the L2-style engine and the strategy see; the per-order map is what the L3 queue model
uses to reconstruct FIFO priority.

`BTreeMarketDepth` implements both L2 and L3 traits; `HashMapMarketDepth` and
`ROIVectorMarketDepth` do the same, differing only in the ladder container.

---

## 5. Latency models

### 5.1 Order entry / response latency (`backtest/models/latency.rs`)

```rust
trait LatencyModel {
    fn entry(&mut self, timestamp: i64, order: &Order) -> i64;    // local -> exchange
    fn response(&mut self, timestamp: i64, order: &Order) -> i64; // exchange -> local
}
```

* **`ConstantLatency { entry_latency, response_latency }`** — returns constants.
* **`IntpOrderLatency`** — loads historical `OrderLatencyRow { req_ts, exch_ts, resp_ts }` and
  linearly interpolates `exch_ts - req_ts` and `resp_ts - exch_ts` for the current timestamp.
* **Negative latency is a rejection signal**: if `entry() < 0`, the request never reaches the
  matching engine; the local receives a rejection after `-latency` (see `LocalToExch::request`).
  Zero exchange timestamps in historical data are treated the same way.

### 5.2 Bidirectional order buses (`backtest/order.rs`)

`OrderBus` is a `VecDeque<(Order, i64)>` wrapped in `Rc<UnsafeCell<...>>` so the local and exchange
handles share the same queue. `append` clamps the timestamp to be monotonically non-decreasing
(`timestamp.max(latest)`), guaranteeing in-order delivery.

* `LocalToExch::request(order, reject)`:
  * `l = latency.entry(order.local_timestamp, &order)`
  * `l < 0` → call `reject`, deliver to local at `local_ts - l`
  * else → append to `to_exch` at `local_ts + l`
* `ExchToLocal::respond(order)`:
  * append to `to_local` at `order.exch_timestamp + latency.response(...)`
* `receive(receipt_timestamp)` pops only when the head timestamp equals the current timestamp
  (asserts head > receipt otherwise).

### 5.3 Feed latency

Feed latency is **not** a separate queue: every `Event` already carries both `exch_ts` and
`local_ts`. The exchange processor consumes the event at `exch_ts`; the local processor consumes the
same event at `local_ts`. The difference `local_ts - exch_ts` is the feed latency.

`FeedLatencyAdjustment` (`backtest/data/reader.rs`) adds a constant `latency_offset` to every
`local_ts` at load time (used for cross-site backtests) and rejects data where
`local_ts <= exch_ts` after adjustment.

`Local::process` records `last_feed_latency = Some((ev.exch_ts, ev.local_ts))`; the live bot does
the same in `live/bot.rs`.

### 5.4 Discrete-event time advancement (`backtest/mod.rs::goto`)

Four event intents are merged by timestamp in `EventSet`:

1. `LocalData` — next local feed row (`local_ts`)
2. `ExchData` — next exchange feed row (`exch_ts`)
3. `LocalOrder` — next order response due at the local (`to_local` head)
4. `ExchOrder` — next order request due at the exchange (`to_exch` head)

`goto(timestamp)` pops the earliest event; if it is beyond the requested time it stops. This is the
mechanism that makes latency deterministic: an order submitted at `t` is processed at
`t + entry`, and its ack is delivered at `t + entry + response`.

---

## 6. Queue position, FIFO depletion and partial fills

### 6.1 L2 queue models (`backtest/models/queue.rs`)

```rust
trait QueueModel<MD> {
    fn new_order(&self, order: &mut Order, depth: &MD);
    fn trade(&self, order: &mut Order, qty: f64, depth: &MD);
    fn depth(&self, order: &mut Order, prev_qty: f64, new_qty: f64, depth: &MD);
    fn is_filled(&self, order: &mut Order, depth: &MD) -> f64;
}
```

**`RiskAdverseQueueModel`** (conservative FIFO quantity-ahead):

* `new_order`: `q = qty at our price level` (quantity ahead of us).
* `trade(qty)`: `q -= qty` — only trades at our price advance the queue.
* `depth(prev, new)`: `q = min(q, new)` — if the level shrinks, we cannot be behind more than the
  new total.
* `is_filled`: `exec = round(-q / lot_size)`; if `exec > 0`, reset `q = 0` and return
  `exec * lot_size`, else `0`.

**`ProbQueueModel<P>`** (probabilistic):

* State `QueuePos { front_q_qty, cum_trade_qty }`.
* `trade`: `front -= qty; cum_trade += qty`.
* `depth`: `chg = prev - new - cum_trade` (subtract trades to avoid double counting);
  if `chg < 0` → `front = min(front, new)`;
  else `front = front - (1-prob)*chg + min(back - prob*chg, 0)`, clamped to `new`.
* `prob(front, back)` supplied by `PowerProbQueueFunc` (`(back/front)^n` normalized) or
  `LogProbQueueFunc` (`log(1+x)` normalized).

### 6.2 Fill conditions (`PartialFillExchange`)

For a resting **bid** order (buy) and an incoming sell trade at `price_tick`:

| relation | action |
|---|---|
| `order.price_tick > trade_tick` | full fill at `order.price_tick` (price improvement) |
| `order.price_tick == trade_tick` | `queue.trade(qty)`; `is_filled()` → partial/full fill |
| `order.price_tick < trade_tick` | no fill |

Sell orders are symmetric against buy trades. When the best bid/ask moves through a resting order,
`on_best_bid_update` / `on_best_ask_update` fully fills every order at the crossed prices.

`fill()` sets `maker`, `exec_price_tick`, `exec_qty`, decrements `leaves_qty`, sets
`PartiallyFilled` or `Filled`, applies the fill to `State` (position/balance/fee), and schedules the
response through `ExchToLocal::respond`.

### 6.3 L3 order-level FIFO (`L3FIFOQueueModel`)

State:

```rust
backtest_orders: HashMap<OrderId, (Side, i64)>,   // our orders -> location
mkt_feed_orders: HashMap<OrderId, (Side, i64)>,   // venue orders -> location
bid_queue: HashMap<i64, VecDeque<Order>>,         // per-price FIFO
ask_queue: HashMap<i64, VecDeque<Order>>,
```

* `add_market_feed_order` pushes a venue order at the back of its price queue.
* `add_backtest_order` pushes our order at the back and records its location.
* `fill_market_feed_order::<DELETE>(id, ev)`:
  * if the fill price is better than the current best, first fill all our orders through that price;
  * then walk the price queue from the front: every **backtest** order encountered before the filled
    venue order is filled (FIFO ahead of the aggressor); venue orders are skipped; the target is
    removed if `DELETE`.
* `on_best_bid_update` / `on_best_ask_update` fill all our orders crossed by the new best.
* `cancel_backtest_order` / `cancel_market_feed_order` remove by id from the per-price `VecDeque`.
* `modify_*` removes and re-inserts at the back (queue position reset) when price changes or size
  increases.

This is strict price-time FIFO at the order level, unlike the L2 quantity-ahead approximation.

---

## 7. Fees and state (`models/fee.rs`, `state.rs`)

Fee models: `TradingValueFeeModel` (rate × notional), `TradingQtyFeeModel` (rate × quantity),
`FlatPerTradeFeeModel`, with `CommonFees { maker, taker }` and optional `DirectionalFees`
(buyer/seller stamp duty).

`State::apply_fill`:

```rust
amount = asset_type.amount(exec_price, exec_qty);
position += exec_qty * side.sign;
balance  -= amount * side.sign;
fee      += fee_model.amount(order, amount);
num_trades += 1; trading_volume += exec_qty; trading_value += amount;
```

---

## 8. Clean-room mapping (this crate)

| Upstream concept | Clean-room file | Simplification |
|---|---|---|
| `ROIVectorMarketDepth` | `src/depth.rs` `L2Book` | fixed `Vec<f64>` bid/ask ladders, O(1) update, no alloc |
| `ConstantLatency` + `OrderBus` | `src/latency.rs` | preallocated ring buffers; added `IntpLatency` |
| `RiskAdverseQueueModel` | `src/queue.rs` `RiskAdverseQueue` | same quantity-ahead math |
| `ProbQueueModel` | `src/queue.rs` `ProbQueue` | power/log probability |
| `L3FIFOQueueModel` | `src/queue.rs` `FifoQueues` | per-price `VecDeque`, order-level FIFO |
| `PartialFillExchange` | `src/exchange.rs` | L2 depth + trades, partial fills, maker/taker fees |
| `Backtest::goto` | `src/replay.rs` | pre-sorted binary-heap event queue, deterministic |
| `State` | `src/exchange.rs` `Metrics` | fills, notional, fees, position/balance, checksum |
| npy readers | `src/sample.rs`, `src/data.rs` | deterministic L2/L3 generators + CSV loader |
| risk / kill-switch (project rule) | `src/risk.rs` | max position, idempotent ids, daily drawdown halt |

Implemented beyond the original minimum: L1/BBO, snapshots and clear, FOK/IOC/GTX, market orders,
cancel/modify, L3 market-by-order add/fill/cancel, value/quantity/flat/directional fees,
historical interpolated latency, and a risk layer (max position, idempotent ids, daily kill
switch). Still out of scope: live order routing and Python bindings.

### Zero-allocation / determinism notes

* The hot path (`process_feed`) only indexes preallocated `Vec`s and `VecDeque`s; no `HashMap`,
  no formatting, no `Vec::new()` per tick.
* Event timestamps are integer nanoseconds; the replay queue is a binary heap keyed by
  `(time, sequence)`, so ties are broken deterministically by insertion order.
* Running the replay twice yields identical `Metrics` (including an integer/f64 checksum).