//! CSV tick loader.
//!
//! Expected header (the header row is optional):
//!
//! ```text
//! exch_ts,local_ts,kind,side,px,qty,order_id
//! ```
//!
//! `kind` is one of `depth`, `bbo`, `snapshot`, `clear`, `trade`, `add`, `cancel`, `modify`,
//! `fill`. `side` is `buy` or `sell`. `order_id` is optional and defaults to 0.

use crate::types::{Side, Tick, TickKind};

/// Parse error with the offending line number.
#[derive(Debug)]
pub struct ParseError {
    pub line: usize,
    pub message: String,
}

fn parse_kind(s: &str) -> Option<TickKind> {
    Some(match s.to_ascii_lowercase().as_str() {
        "depth" => TickKind::Depth,
        "bbo" => TickKind::Bbo,
        "snapshot" => TickKind::Snapshot,
        "clear" => TickKind::Clear,
        "trade" => TickKind::Trade,
        "add" | "add_order" => TickKind::AddOrder,
        "cancel" | "cancel_order" => TickKind::CancelOrder,
        "modify" | "modify_order" => TickKind::ModifyOrder,
        "fill" => TickKind::Fill,
        _ => return None,
    })
}

/// Load ticks from a CSV string.
pub fn load_csv(input: &str) -> Result<Vec<Tick>, ParseError> {
    let mut out = Vec::new();
    for (idx, raw) in input.lines().enumerate() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let fields: Vec<&str> = line.split(',').map(|s| s.trim()).collect();
        if fields.is_empty() || fields[0].eq_ignore_ascii_case("exch_ts") {
            continue; // header
        }
        if fields.len() < 6 {
            return Err(ParseError {
                line: idx + 1,
                message: format!("expected at least 6 fields, got {}", fields.len()),
            });
        }
        let exch_ts = fields[0].parse::<i64>().map_err(|e| ParseError {
            line: idx + 1,
            message: format!("bad exch_ts: {e}"),
        })?;
        let local_ts = fields[1].parse::<i64>().map_err(|e| ParseError {
            line: idx + 1,
            message: format!("bad local_ts: {e}"),
        })?;
        let kind = parse_kind(fields[2]).ok_or_else(|| ParseError {
            line: idx + 1,
            message: format!("unknown kind {:?}", fields[2]),
        })?;
        let side = match fields[3].to_ascii_lowercase().as_str() {
            "buy" | "b" => Side::Buy,
            "sell" | "s" => Side::Sell,
            other => {
                return Err(ParseError {
                    line: idx + 1,
                    message: format!("unknown side {other:?}"),
                })
            }
        };
        let px = fields[4].parse::<f64>().map_err(|e| ParseError {
            line: idx + 1,
            message: format!("bad px: {e}"),
        })?;
        let qty = fields[5].parse::<f64>().map_err(|e| ParseError {
            line: idx + 1,
            message: format!("bad qty: {e}"),
        })?;
        let order_id = if fields.len() > 6 && !fields[6].is_empty() {
            fields[6].parse::<u64>().map_err(|e| ParseError {
                line: idx + 1,
                message: format!("bad order_id: {e}"),
            })?
        } else {
            0
        };
        out.push(Tick {
            exch_ts,
            local_ts,
            kind,
            side,
            px,
            qty,
            order_id,
        });
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_header_and_rows() {
        let csv = "exch_ts,local_ts,kind,side,px,qty,order_id\n\
                   0,2000000,depth,buy,100.0,3.0,0\n\
                   1000000,3000000,trade,sell,100.0,2.0,0\n";
        let ticks = load_csv(csv).unwrap();
        assert_eq!(ticks.len(), 2);
        assert_eq!(ticks[0].kind, TickKind::Depth);
        assert_eq!(ticks[0].side, Side::Buy);
        assert_eq!(ticks[1].local_ts, 3_000_000);
    }

    #[test]
    fn rejects_bad_kind() {
        let err = load_csv("0,0,wat,buy,1,1").unwrap_err();
        assert_eq!(err.line, 1);
    }
}
