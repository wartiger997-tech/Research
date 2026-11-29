//! Benchmark: naive mid-price fills vs. queue-aware fills with 5 ms order-entry latency.
//!
//! Run with:
//!
//! ```text
//! cargo run --release --bin a1-bench
//! ```

use std::time::Instant;

use a1_lob_simulator::{
    generate, generate_l3, ConstantLatency, Engine, FeeModel, L2Book, Periodic, RiskAdverseQueue,
    SampleConfig, Side, Tick, TickKind,
};

const RESPONSE_LATENCY_NS: i64 = 1_000_000; // 1 ms
const ORDER_QTY: f64 = 3.0;

#[derive(Default)]
struct Summary {
    orders: u64,
    ordered_qty: f64,
    fills: u64,
    partial_fills: u64,
    exec_qty: f64,
    notional: f64,
    fees: f64,
    /// Mean adverse slippage in basis points vs. the mid at fill time.
    slip_bps: f64,
    avg_px: f64,
}

impl Summary {
    fn fill_ratio(&self) -> f64 {
        if self.ordered_qty == 0.0 {
            0.0
        } else {
            self.exec_qty / self.ordered_qty
        }
    }
}

/// Mid price series keyed by exchange timestamp, for slippage accounting.
fn mid_series(ticks: &[Tick], tick_size: f64, lot_size: f64) -> Vec<(i64, f64)> {
    let mut book = L2Book::new(tick_size, lot_size, 0, 20_000);
    let mut out = Vec::with_capacity(ticks.len());
    for t in ticks {
        let level = book.price_to_tick(t.px);
        let mut changed = true;
        match t.kind {
            TickKind::Depth => match t.side {
                Side::Buy => {
                    book.update_bid(t.px, t.qty, t.exch_ts);
                }
                Side::Sell => {
                    book.update_ask(t.px, t.qty, t.exch_ts);
                }
            },
            TickKind::Bbo => match t.side {
                Side::Buy => {
                    book.update_best_bid(t.px, t.qty, t.exch_ts);
                }
                Side::Sell => {
                    book.update_best_ask(t.px, t.qty, t.exch_ts);
                }
            },
            TickKind::Snapshot => book.apply_snapshot(t.side, t.px, t.qty, t.exch_ts),
            TickKind::Clear => book.clear(t.side),
            TickKind::AddOrder => {
                let cur = book.qty_at(t.side, level);
                set_level(&mut book, t.side, level, cur + t.qty, t.exch_ts);
            }
            TickKind::CancelOrder | TickKind::Fill => {
                let cur = book.qty_at(t.side, level);
                set_level(&mut book, t.side, level, (cur - t.qty).max(0.0), t.exch_ts);
            }
            TickKind::ModifyOrder => {
                set_level(&mut book, t.side, level, t.qty, t.exch_ts);
            }
            TickKind::Trade => changed = false,
        }
        if changed {
            out.push((t.exch_ts, book.mid()));
        }
    }
    out
}

fn set_level(book: &mut L2Book, side: Side, level: i64, qty: f64, ts: i64) {
    let px = book.tick_to_price(level);
    match side {
        Side::Buy => {
            book.update_bid(px, qty, ts);
        }
        Side::Sell => {
            book.update_ask(px, qty, ts);
        }
    }
}

fn mid_at(series: &[(i64, f64)], ts: i64) -> f64 {
    match series.binary_search_by_key(&ts, |(t, _)| *t) {
        Ok(i) => series[i].1,
        Err(0) => f64::NAN,
        Err(i) => series[i - 1].1,
    }
}

fn summarize(
    orders: u64,
    fills: &[(f64, f64, Side, i64)],
    fees: f64,
    series: &[(i64, f64)],
) -> Summary {
    let mut s = Summary {
        orders,
        fills: fills.len() as u64,
        fees,
        ..Summary::default()
    };
    let mut slip_sum = 0.0;
    let mut counted = 0;
    for &(px, qty, side, ts) in fills {
        s.exec_qty += qty;
        s.notional += px * qty;
        s.avg_px += px * qty;
        let mid = mid_at(series, ts);
        if mid.is_finite() && mid > 0.0 {
            // Positive = paid above mid (buy) or sold below mid (sell).
            slip_sum += side.sign() * (px - mid) / mid * 10_000.0;
            counted += 1;
        }
    }
    if counted > 0 {
        s.slip_bps = slip_sum / counted as f64;
    }
    if s.exec_qty > 0.0 {
        s.avg_px /= s.exec_qty;
    }
    s
}

fn print_row(label: &str, s: &Summary) {
    println!(
        "{:<28} fill_ratio={:6.2}%  fills={:5}  partial={:4}  exec_qty={:9.2}  avg_px={:9.4}  slip={:7.2}bps  fees={:8.2}",
        label,
        s.fill_ratio() * 100.0,
        s.fills,
        s.partial_fills,
        s.exec_qty,
        s.avg_px,
        s.slip_bps,
        s.fees,
    );
}

fn main() {
    let mut iterations = 4_000usize;
    let mut seed = 0x00A1_5EEDu64;
    let mut entry_ms = 5i64;
    let mut mode = "l2".to_string();
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--ticks" | "-n" => {
                iterations = args
                    .next()
                    .and_then(|v| v.parse().ok())
                    .unwrap_or(iterations);
            }
            "--seed" => {
                seed = args.next().and_then(|v| v.parse().ok()).unwrap_or(seed);
            }
            "--entry-ms" => {
                entry_ms = args.next().and_then(|v| v.parse().ok()).unwrap_or(entry_ms);
            }
            "--mode" => {
                mode = args.next().unwrap_or_else(|| mode.clone());
            }
            "--help" | "-h" => {
                println!("usage: a1-bench [--ticks N] [--seed N] [--entry-ms N] [--mode l2|l3]");
                return;
            }
            other => eprintln!("unknown argument: {other}"),
        }
    }

    let cfg = SampleConfig {
        iterations,
        seed,
        ..SampleConfig::default()
    };
    let ticks = if mode == "l3" {
        generate_l3(&cfg)
    } else {
        generate(&cfg)
    };
    let entry_latency_ns = entry_ms * 1_000_000;

    println!("== A1 LOB replay benchmark (mode={mode}) ==");
    println!(
        "ticks={}  tick_size={}  feed_latency={}ms  entry_latency={}ms  response_latency={}ms",
        ticks.len(),
        cfg.tick_size,
        cfg.feed_latency_ns / 1_000_000,
        entry_latency_ns / 1_000_000,
        RESPONSE_LATENCY_NS / 1_000_000,
    );
    println!();

    // ---- Queue-aware + latency ----
    let make_engine = || {
        Engine::new(
            L2Book::new(cfg.tick_size, 1.0, cfg.base_tick, cfg.max_tick),
            ConstantLatency::new(entry_latency_ns, RESPONSE_LATENCY_NS),
            RiskAdverseQueue,
            FeeModel::new(0.0001, 0.0005),
            64,
            64,
        )
    };

    let mut engine = make_engine();
    let mut strat = Periodic::new(50, 50, ORDER_QTY);
    let m = engine.run(&ticks, &mut strat);

    let series = mid_series(&ticks, cfg.tick_size, 1.0);
    let fills: Vec<(f64, f64, Side, i64)> = engine
        .exch
        .fills
        .iter()
        .map(|f| (f.price, f.qty, f.side, f.ts))
        .collect();
    let queue_summary = summarize(1_000, &fills, m.fees, &series);
    // `orders` is set from the strategy's id counter below.
    let mut queue_summary = queue_summary;
    queue_summary.orders = strat.orders();
    queue_summary.ordered_qty = queue_summary.orders as f64 * ORDER_QTY;
    queue_summary.partial_fills = m.partial_fills;

    // ---- Naive mid-price, zero latency ----
    let mut naive = Summary::default();
    let mut naive_fee = 0.0;
    {
        let mut book = L2Book::new(cfg.tick_size, 1.0, cfg.base_tick, cfg.max_tick);
        let mut next_id = 1u64;
        for (i, t) in ticks.iter().enumerate() {
            let level = book.price_to_tick(t.px);
            match t.kind {
                TickKind::Depth => match t.side {
                    Side::Buy => {
                        book.update_bid(t.px, t.qty, t.exch_ts);
                    }
                    Side::Sell => {
                        book.update_ask(t.px, t.qty, t.exch_ts);
                    }
                },
                TickKind::Bbo => match t.side {
                    Side::Buy => {
                        book.update_best_bid(t.px, t.qty, t.exch_ts);
                    }
                    Side::Sell => {
                        book.update_best_ask(t.px, t.qty, t.exch_ts);
                    }
                },
                TickKind::Snapshot => book.apply_snapshot(t.side, t.px, t.qty, t.exch_ts),
                TickKind::Clear => book.clear(t.side),
                TickKind::AddOrder => {
                    let cur = book.qty_at(t.side, level);
                    set_level(&mut book, t.side, level, cur + t.qty, t.exch_ts);
                }
                TickKind::CancelOrder | TickKind::Fill => {
                    let cur = book.qty_at(t.side, level);
                    set_level(&mut book, t.side, level, (cur - t.qty).max(0.0), t.exch_ts);
                }
                TickKind::ModifyOrder => {
                    set_level(&mut book, t.side, level, t.qty, t.exch_ts);
                }
                TickKind::Trade => {}
            }
            let c = i;
            let mut fill = |side: Side, mid: f64, id: u64| {
                // Naive: full fill at mid, taker fee.
                naive.orders += 1;
                naive.ordered_qty += ORDER_QTY;
                naive.fills += 1;
                naive.exec_qty += ORDER_QTY;
                naive.notional += mid * ORDER_QTY;
                naive.avg_px += mid * ORDER_QTY;
                naive_fee += 0.0005 * mid * ORDER_QTY;
                let _ = (side, id);
            };
            if c % 50 == 0 {
                let bid = book.best_bid();
                let ask = book.best_ask();
                let mid = book.mid();
                if bid.is_finite() && mid.is_finite() {
                    fill(Side::Buy, mid, next_id);
                    next_id += 1;
                }
                if ask.is_finite() && mid.is_finite() {
                    fill(Side::Sell, mid, next_id);
                    next_id += 1;
                }
            }
        }
        naive.fees = naive_fee;
        if naive.exec_qty > 0.0 {
            naive.avg_px /= naive.exec_qty;
        }
    }

    print_row("naive mid (0 latency)", &naive);
    print_row("queue-aware (5ms entry)", &queue_summary);
    println!();
    println!(
        "queue-aware improvement: fill_ratio {:+.2} pp, avg_px {:+.4}, fees {:+.2}",
        (queue_summary.fill_ratio() - naive.fill_ratio()) * 100.0,
        queue_summary.avg_px - naive.avg_px,
        queue_summary.fees - naive.fees,
    );

    // ---- Determinism check ----
    let mut engine2 = make_engine();
    let mut strat2 = Periodic::new(50, 50, ORDER_QTY);
    let m2 = engine2.run(&ticks, &mut strat2);
    assert_eq!(m.fills, m2.fills);
    assert_eq!(m.exec_qty.to_bits(), m2.exec_qty.to_bits());
    assert_eq!(m.checksum.to_bits(), m2.checksum.to_bits());
    println!("\ndeterminism: OK (checksum {:+.6})", m.checksum);

    // ---- Tick-to-signal latency ----
    let mut hot = a1_lob_simulator::Exchange::new(
        L2Book::new(cfg.tick_size, 1.0, cfg.base_tick, cfg.max_tick),
        ConstantLatency::new(0, 0),
        RiskAdverseQueue,
        FeeModel::new(0.0, 0.0),
        64,
    );
    let start = Instant::now();
    for t in &ticks {
        hot.process_feed(t);
    }
    let elapsed = start.elapsed();
    let per_tick_ns = elapsed.as_nanos() as f64 / ticks.len() as f64;
    println!(
        "tick-to-signal: {} ticks in {:?} => {:.3} us/tick ({:.1} ns/tick)",
        ticks.len(),
        elapsed,
        per_tick_ns / 1_000.0,
        per_tick_ns,
    );
}
