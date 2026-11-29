//! Fee models (upstream `models/fee.rs`): value, quantity, flat-per-trade and directional.

use crate::types::Order;

/// How the fee is computed.
#[derive(Copy, Clone, PartialEq, Eq, Debug)]
pub enum FeeKind {
    /// `rate * notional` (maker/taker).
    Value,
    /// `rate * executed quantity` (maker/taker).
    Quantity,
    /// Fixed amount per fill (maker/taker).
    FlatPerTrade,
    /// Value fee plus a directional (buyer/seller) component.
    Directional,
}

/// Maker/taker fee model with optional directional surcharges.
#[derive(Copy, Clone, Debug)]
pub struct FeeModel {
    pub kind: FeeKind,
    pub maker_fee: f64,
    pub taker_fee: f64,
    pub buyer_fee: f64,
    pub seller_fee: f64,
}

impl FeeModel {
    /// Value-based maker/taker fees (default).
    pub fn new(maker_fee: f64, taker_fee: f64) -> Self {
        Self {
            kind: FeeKind::Value,
            maker_fee,
            taker_fee,
            buyer_fee: 0.0,
            seller_fee: 0.0,
        }
    }

    /// Quantity-based maker/taker fees.
    pub fn quantity(maker_fee: f64, taker_fee: f64) -> Self {
        Self {
            kind: FeeKind::Quantity,
            ..Self::new(maker_fee, taker_fee)
        }
    }

    /// Flat fee per fill.
    pub fn flat_per_trade(maker_fee: f64, taker_fee: f64) -> Self {
        Self {
            kind: FeeKind::FlatPerTrade,
            ..Self::new(maker_fee, taker_fee)
        }
    }

    /// Value fee plus buyer/seller surcharges (e.g. stamp duty).
    pub fn directional(maker_fee: f64, taker_fee: f64, buyer_fee: f64, seller_fee: f64) -> Self {
        Self {
            kind: FeeKind::Directional,
            buyer_fee,
            seller_fee,
            ..Self::new(maker_fee, taker_fee)
        }
    }

    /// Fee charged on `notional` for this order.
    #[inline]
    pub fn amount(&self, order: &Order, notional: f64) -> f64 {
        let rate = if order.maker {
            self.maker_fee
        } else {
            self.taker_fee
        };
        match self.kind {
            FeeKind::Value => rate * notional,
            FeeKind::Quantity => rate * order.exec_qty,
            FeeKind::FlatPerTrade => rate,
            FeeKind::Directional => {
                let directional = match order.side {
                    crate::types::Side::Buy => self.buyer_fee,
                    crate::types::Side::Sell => self.seller_fee,
                };
                (rate + directional) * notional
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::{OrdType, Side, TimeInForce};

    fn order() -> Order {
        let mut o = Order::new(1, Side::Buy, 100, 1.0, OrdType::Limit, TimeInForce::Gtc, 0);
        o.exec_qty = 2.0;
        o
    }

    #[test]
    fn maker_and_taker_rates() {
        let fee = FeeModel::new(0.0001, 0.0005);
        let mut o = order();
        o.maker = true;
        assert!((fee.amount(&o, 1000.0) - 0.1).abs() < 1e-12);
        o.maker = false;
        assert!((fee.amount(&o, 1000.0) - 0.5).abs() < 1e-12);
    }

    #[test]
    fn quantity_and_flat_models() {
        let mut o = order();
        o.maker = true;
        let q = FeeModel::quantity(0.01, 0.02);
        assert!((q.amount(&o, 9999.0) - 0.02).abs() < 1e-12);
        let f = FeeModel::flat_per_trade(1.0, 2.0);
        assert!((f.amount(&o, 9999.0) - 1.0).abs() < 1e-12);
    }

    #[test]
    fn directional_adds_buyer_fee() {
        let fee = FeeModel::directional(0.0001, 0.0005, 0.001, 0.0);
        let mut o = order();
        o.maker = true;
        assert!((fee.amount(&o, 1000.0) - 1.1).abs() < 1e-12);
    }
}
