//! Validated simulation configuration.
//!
//! Production entry points should build a [`SimConfig`], call [`SimConfig::validate`], and only
//! then construct the book/engine. This keeps invalid user input from reaching the hot path.

use std::fmt;

use crate::sample::SampleConfig;

/// Error returned when a [`SimConfig`] is invalid.
#[derive(Copy, Clone, PartialEq, Eq, Debug)]
pub enum ConfigError {
    InvalidTickSize,
    InvalidLotSize,
    InvalidRange,
    InvalidLatency,
    InvalidCapacity,
    InvalidRisk,
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let msg = match self {
            ConfigError::InvalidTickSize => "tick_size must be > 0",
            ConfigError::InvalidLotSize => "lot_size must be > 0",
            ConfigError::InvalidRange => "max_tick must be >= min_tick",
            ConfigError::InvalidLatency => "latencies must be >= 0",
            ConfigError::InvalidCapacity => "capacities must be > 0",
            ConfigError::InvalidRisk => "risk limits must be >= 0 and initial_equity > 0",
        };
        f.write_str(msg)
    }
}

impl std::error::Error for ConfigError {}

/// Fully validated simulation parameters.
#[derive(Copy, Clone, Debug)]
pub struct SimConfig {
    pub tick_size: f64,
    pub lot_size: f64,
    pub min_tick: i64,
    pub max_tick: i64,
    pub entry_latency_ns: i64,
    pub response_latency_ns: i64,
    pub feed_latency_ns: i64,
    pub maker_fee: f64,
    pub taker_fee: f64,
    pub max_position: f64,
    pub max_order_qty: f64,
    pub max_daily_loss: f64,
    pub initial_equity: f64,
    pub order_capacity: usize,
    pub event_capacity: usize,
}

impl Default for SimConfig {
    fn default() -> Self {
        Self {
            tick_size: 0.01,
            lot_size: 1.0,
            min_tick: 0,
            max_tick: 20_000,
            entry_latency_ns: 5_000_000,
            response_latency_ns: 1_000_000,
            feed_latency_ns: 2_000_000,
            maker_fee: 0.0001,
            taker_fee: 0.0005,
            max_position: 1_000.0,
            max_order_qty: 100.0,
            max_daily_loss: 10_000.0,
            initial_equity: 100_000.0,
            order_capacity: 1_024,
            event_capacity: 4_096,
        }
    }
}

impl SimConfig {
    /// Validate all fields. Returns the first violation found.
    pub fn validate(&self) -> Result<(), ConfigError> {
        if !self.tick_size.is_finite() || self.tick_size <= 0.0 {
            return Err(ConfigError::InvalidTickSize);
        }
        if !self.lot_size.is_finite() || self.lot_size <= 0.0 {
            return Err(ConfigError::InvalidLotSize);
        }
        if self.max_tick < self.min_tick {
            return Err(ConfigError::InvalidRange);
        }
        if self.entry_latency_ns < 0 || self.response_latency_ns < 0 || self.feed_latency_ns < 0 {
            return Err(ConfigError::InvalidLatency);
        }
        if self.order_capacity == 0 || self.event_capacity == 0 {
            return Err(ConfigError::InvalidCapacity);
        }
        if !self.max_position.is_finite()
            || !self.max_order_qty.is_finite()
            || !self.max_daily_loss.is_finite()
            || !self.initial_equity.is_finite()
            || self.max_position < 0.0
            || self.max_order_qty < 0.0
            || self.max_daily_loss < 0.0
            || self.initial_equity <= 0.0
        {
            return Err(ConfigError::InvalidRisk);
        }
        Ok(())
    }

    /// Build a sample-data config from this simulation config.
    pub fn sample(&self, iterations: usize, seed: u64) -> SampleConfig {
        SampleConfig {
            iterations,
            tick_size: self.tick_size,
            base_tick: self.min_tick,
            max_tick: self.max_tick,
            feed_latency_ns: self.feed_latency_ns,
            trade_every: 3,
            seed,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_is_valid() {
        assert_eq!(SimConfig::default().validate(), Ok(()));
    }

    #[test]
    fn rejects_bad_values() {
        let c = SimConfig {
            tick_size: 0.0,
            ..SimConfig::default()
        };
        assert_eq!(c.validate(), Err(ConfigError::InvalidTickSize));
        let c = SimConfig {
            max_tick: -1,
            ..SimConfig::default()
        };
        assert_eq!(c.validate(), Err(ConfigError::InvalidRange));
        let c = SimConfig {
            initial_equity: 0.0,
            ..SimConfig::default()
        };
        assert_eq!(c.validate(), Err(ConfigError::InvalidRisk));
    }
}
