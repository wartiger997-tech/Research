//! # A1 — Zero-Allocation LOB & Tick Replay Simulator
//!
//! A clean-room, deterministic Level-2/Level-3 limit-order-book simulator with:
//!
//! * a fixed-array L2 price ladder ([`depth::L2Book`]) — O(1), allocation-free updates;
//! * L1/BBO, snapshot and clear handling;
//! * constant / interpolated latency and preallocated order + action rings ([`latency`]);
//! * FIFO queue-position depletion with partial fills ([`queue::RiskAdverseQueue`]) and an
//!   order-level FIFO queue ([`queue::FifoQueues`]);
//! * limit / market orders, GTC / IOC / FOK / GTX time-in-force, cancel and modify;
//! * maker/taker, quantity, flat and directional fees ([`fees::FeeModel`]);
//! * risk guardrails: max position, max order size, idempotent ids, daily kill switch
//!   ([`risk::RiskManager`]);
//! * a deterministic discrete-event replay loop ([`replay::Engine`]);
//! * deterministic synthetic tick data ([`sample`]) and a CSV loader ([`data`]);
//! * a benchmark binary (`a1-bench`) comparing naive mid-price fills against queue-aware fills
//!   with 5 ms order-entry latency.
//!
//! See `REVERSE_ENGINEERING.md` for the upstream blueprint this was derived from.

pub mod config;
pub mod data;
pub mod depth;
pub mod exchange;
pub mod fees;
pub mod ffi;
pub mod latency;
pub mod queue;
pub mod replay;
pub mod report;
pub mod risk;
pub mod sample;
pub mod strategy;
pub mod types;

pub use config::{ConfigError, SimConfig};
pub use data::{load_csv, ParseError};
pub use depth::L2Book;
pub use exchange::{Exchange, Metrics};
pub use fees::{FeeKind, FeeModel};
pub use latency::{
    ActionRing, ConstantLatency, IntpLatency, LatencyModel, LatencyPoint, OrderBuses, OrderRing,
};
pub use queue::{FifoQueues, ProbQueue, QueueFill, RiskAdverseQueue};
pub use replay::{Engine, Strategy};
pub use report::{fills_csv, metrics_json};
pub use risk::{RiskError, RiskManager};
pub use sample::{generate, generate_l3, SampleConfig};
pub use strategy::Periodic;
pub use types::{
    Fill, OrdType, Order, OrderAction, OrderId, OrderRequest, OrderStatus, Side, Tick, TickKind,
    TimeInForce, INVALID_MAX, INVALID_MIN,
};
