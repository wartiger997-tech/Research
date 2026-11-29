//! Deterministic JSON / CSV report writers (no external serialization dependencies).

use crate::exchange::Metrics;
use crate::types::Fill;

/// Serialize metrics to a compact JSON object.
pub fn metrics_json(m: &Metrics, position: f64, balance: f64, equity: f64) -> String {
    format!(
        "{{\
\"fills\":{},\"partial_fills\":{},\"exec_qty\":{:.6},\"notional\":{:.6},\
\"fees\":{:.6},\"checksum\":{:.6},\"position\":{:.6},\"balance\":{:.6},\"equity\":{:.6}}}",
        m.fills,
        m.partial_fills,
        m.exec_qty,
        m.notional,
        m.fees,
        m.checksum,
        position,
        balance,
        equity,
    )
}

/// Serialize fills to CSV.
pub fn fills_csv(fills: &[Fill]) -> String {
    let mut out = String::with_capacity(fills.len() * 64 + 64);
    out.push_str("order_id,side,price,qty,maker,ts\n");
    for f in fills {
        out.push_str(&format!(
            "{},{},{:.6},{:.6},{},{}\n",
            f.order_id,
            if f.side == crate::types::Side::Buy {
                "buy"
            } else {
                "sell"
            },
            f.price,
            f.qty,
            f.maker,
            f.ts,
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::Side;

    #[test]
    fn json_is_parseable_shape() {
        let m = Metrics {
            fills: 2,
            partial_fills: 1,
            exec_qty: 3.0,
            notional: 300.0,
            fees: 0.15,
            checksum: 300.0,
        };
        let s = metrics_json(&m, 1.0, -300.0, 1.0);
        assert!(s.contains("\"fills\":2"));
        assert!(s.contains("\"position\":1.000000"));
    }

    #[test]
    fn csv_has_header_and_rows() {
        let fills = vec![Fill {
            order_id: 1,
            side: Side::Buy,
            price: 10.0,
            qty: 2.0,
            maker: true,
            ts: 5,
        }];
        let csv = fills_csv(&fills);
        assert!(csv.starts_with("order_id,side,price,qty,maker,ts\n"));
        assert!(csv.contains("1,buy,10.000000,2.000000,true,5"));
    }
}
