//! Risk guardrails required by the project rules: max position, max order size, idempotent client
//! order ids, and a daily-drawdown kill switch.
//!
//! This is a backtest/paper risk layer only; it never routes orders.

/// Reason an order was rejected by the risk layer.
#[derive(Copy, Clone, PartialEq, Eq, Debug)]
pub enum RiskError {
    /// Duplicate client order id (idempotency violation).
    DuplicateOrderId,
    /// Order quantity exceeds the per-order cap.
    OrderTooLarge,
    /// Resulting position would exceed the position cap.
    PositionLimit,
    /// Trading is halted by the daily drawdown kill switch.
    Halted,
}

/// Aggregate risk state.
pub struct RiskManager {
    pub max_position: f64,
    pub max_order_qty: f64,
    pub max_daily_loss: f64,
    pub day_start_equity: f64,
    pub equity: f64,
    pub halted: bool,
    used_ids: Vec<bool>,
}

impl RiskManager {
    /// Create a manager.
    ///
    /// `max_daily_loss` is expressed as a positive loss amount (e.g. `10_000.0`).
    pub fn new(
        max_position: f64,
        max_order_qty: f64,
        max_daily_loss: f64,
        initial_equity: f64,
        id_capacity: usize,
    ) -> Self {
        Self {
            max_position,
            max_order_qty,
            max_daily_loss,
            day_start_equity: initial_equity,
            equity: initial_equity,
            halted: false,
            used_ids: vec![false; id_capacity.max(16)],
        }
    }

    /// Register a client order id. Returns `false` if it was already used.
    pub fn register(&mut self, id: u64) -> bool {
        let i = id as usize;
        if i >= self.used_ids.len() {
            self.used_ids.resize(i + 1, false);
        }
        if self.used_ids[i] {
            false
        } else {
            self.used_ids[i] = true;
            true
        }
    }

    /// Validate a new order against the limits.
    pub fn check(
        &self,
        qty: f64,
        side: crate::types::Side,
        position: f64,
    ) -> Result<(), RiskError> {
        if self.halted {
            return Err(RiskError::Halted);
        }
        if qty <= 0.0 || qty > self.max_order_qty {
            return Err(RiskError::OrderTooLarge);
        }
        let projected = position + side.sign() * qty;
        if projected.abs() > self.max_position {
            return Err(RiskError::PositionLimit);
        }
        Ok(())
    }

    /// Update the mark equity and evaluate the daily kill switch.
    /// Returns `true` if the kill switch tripped on this call.
    pub fn mark(&mut self, equity: f64) -> bool {
        self.equity = equity;
        let pnl = equity - self.day_start_equity;
        if pnl <= -self.max_daily_loss {
            self.halted = true;
            return true;
        }
        false
    }

    /// Roll the daily PnL baseline (new session).
    pub fn new_day(&mut self, equity: f64) {
        self.day_start_equity = equity;
        self.equity = equity;
        self.halted = false;
    }

    /// Current daily PnL.
    #[inline]
    pub fn daily_pnl(&self) -> f64 {
        self.equity - self.day_start_equity
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::Side;

    #[test]
    fn duplicate_ids_are_rejected() {
        let mut r = RiskManager::new(10.0, 5.0, 100.0, 1000.0, 4);
        assert!(r.register(1));
        assert!(!r.register(1));
        assert!(r.register(2));
    }

    #[test]
    fn position_and_order_caps() {
        let r = RiskManager::new(10.0, 5.0, 100.0, 1000.0, 4);
        assert_eq!(r.check(6.0, Side::Buy, 0.0), Err(RiskError::OrderTooLarge));
        assert_eq!(r.check(5.0, Side::Buy, 8.0), Err(RiskError::PositionLimit));
        assert_eq!(r.check(5.0, Side::Sell, 8.0), Ok(()));
    }

    #[test]
    fn daily_kill_switch_trips() {
        let mut r = RiskManager::new(100.0, 10.0, 50.0, 1000.0, 4);
        assert!(!r.mark(960.0));
        assert!(r.mark(940.0));
        assert!(r.halted);
        assert_eq!(r.check(1.0, Side::Buy, 0.0), Err(RiskError::Halted));
        r.new_day(900.0);
        assert!(!r.halted);
    }
}
