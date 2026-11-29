//! Reusable deterministic strategies for the CLI, benchmark and bindings.

use crate::depth::L2Book;
use crate::replay::Strategy;
use crate::types::{OrderAction, OrderRequest, Side};

/// Submits a deterministic stream of passive limit orders.
pub struct Periodic {
    next_id: u64,
    tick_count: usize,
    buy_every: usize,
    sell_every: usize,
    qty: f64,
}

impl Periodic {
    pub fn new(buy_every: usize, sell_every: usize, qty: f64) -> Self {
        Self {
            next_id: 1,
            tick_count: 0,
            buy_every,
            sell_every,
            qty,
        }
    }

    /// Number of orders generated so far.
    pub fn orders(&self) -> u64 {
        self.next_id - 1
    }
}

impl Strategy for Periodic {
    fn on_tick(&mut self, _ts: i64, book: &L2Book, out: &mut Vec<OrderAction>) {
        let c = self.tick_count;
        self.tick_count += 1;

        if self.buy_every > 0 && c.is_multiple_of(self.buy_every) {
            let bid = book.best_bid();
            if bid.is_finite() {
                out.push(OrderAction::New(OrderRequest::limit(
                    self.next_id,
                    Side::Buy,
                    bid,
                    self.qty,
                )));
                self.next_id += 1;
            }
        }
        if self.sell_every > 0 && c.is_multiple_of(self.sell_every) {
            let ask = book.best_ask();
            if ask.is_finite() {
                out.push(OrderAction::New(OrderRequest::limit(
                    self.next_id,
                    Side::Sell,
                    ask,
                    self.qty,
                )));
                self.next_id += 1;
            }
        }
    }
}
