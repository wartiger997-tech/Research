//! Production-style replay CLI.
//!
//! ```text
//! cargo run --release --bin a1-replay -- --ticks 10000 --seed 42 --out report.json
//! cargo run --release --bin a1-replay -- --csv ticks.csv --entry-ms 5 --out report.json
//! ```

use std::path::PathBuf;

use a1_lob_simulator::{
    fills_csv, generate, generate_l3, load_csv, metrics_json, ConstantLatency, Engine, FeeModel,
    L2Book, Periodic, RiskAdverseQueue, SimConfig, Tick,
};

fn parse_args() -> (
    SimConfig,
    usize,
    u64,
    String,
    Option<PathBuf>,
    Option<PathBuf>,
) {
    let mut cfg = SimConfig::default();
    let mut iterations = 10_000usize;
    let mut seed = 0x00A1_5EEDu64;
    let mut mode = "l2".to_string();
    let mut csv: Option<PathBuf> = None;
    let mut out: Option<PathBuf> = None;

    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--ticks" | "-n" => {
                iterations = args
                    .next()
                    .and_then(|v| v.parse().ok())
                    .unwrap_or(iterations);
            }
            "--seed" => seed = args.next().and_then(|v| v.parse().ok()).unwrap_or(seed),
            "--entry-ms" => {
                cfg.entry_latency_ns =
                    args.next().and_then(|v| v.parse::<i64>().ok()).unwrap_or(5) * 1_000_000;
            }
            "--response-ms" => {
                cfg.response_latency_ns =
                    args.next().and_then(|v| v.parse::<i64>().ok()).unwrap_or(1) * 1_000_000;
            }
            "--mode" => mode = args.next().unwrap_or_else(|| mode.clone()),
            "--csv" => csv = args.next().map(PathBuf::from),
            "--out" => out = args.next().map(PathBuf::from),
            "--help" | "-h" => {
                println!(
                    "usage: a1-replay [--ticks N] [--seed N] [--mode l2|l3] [--csv FILE] \
                     [--entry-ms N] [--response-ms N] [--out FILE]"
                );
                std::process::exit(0);
            }
            other => eprintln!("unknown argument: {other}"),
        }
    }
    (cfg, iterations, seed, mode, csv, out)
}

fn load_ticks(
    cfg: &SimConfig,
    iterations: usize,
    seed: u64,
    mode: &str,
    csv: &Option<PathBuf>,
) -> Result<Vec<Tick>, String> {
    if let Some(path) = csv {
        let text = std::fs::read_to_string(path)
            .map_err(|e| format!("failed to read {}: {e}", path.display()))?;
        return load_csv(&text).map_err(|e| format!("csv error at line {}: {}", e.line, e.message));
    }
    let sample = cfg.sample(iterations, seed);
    Ok(if mode == "l3" {
        generate_l3(&sample)
    } else {
        generate(&sample)
    })
}

fn main() {
    let (cfg, iterations, seed, mode, csv, out) = parse_args();
    if let Err(e) = cfg.validate() {
        eprintln!("invalid configuration: {e}");
        std::process::exit(2);
    }

    let ticks = match load_ticks(&cfg, iterations, seed, &mode, &csv) {
        Ok(t) => t,
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(2);
        }
    };

    let book = L2Book::new(cfg.tick_size, cfg.lot_size, cfg.min_tick, cfg.max_tick);
    let latency = ConstantLatency::new(cfg.entry_latency_ns, cfg.response_latency_ns);
    let fee = FeeModel::new(cfg.maker_fee, cfg.taker_fee);
    let risk = a1_lob_simulator::RiskManager::new(
        cfg.max_position,
        cfg.max_order_qty,
        cfg.max_daily_loss,
        cfg.initial_equity,
        cfg.order_capacity,
    );

    let mut engine = Engine::with_risk(
        book,
        latency,
        RiskAdverseQueue,
        fee,
        cfg.order_capacity,
        cfg.event_capacity,
        risk,
        true,
    );
    let mut strategy = Periodic::new(50, 50, 3.0);
    let m = engine.run(&ticks, &mut strategy);

    let mid = engine.local_book().mid();
    let equity = engine.exch.equity(if mid.is_finite() { mid } else { 0.0 });
    let json = metrics_json(&m, engine.exch.position, engine.exch.balance, equity);
    println!("{json}");

    if let Some(path) = out {
        if let Err(e) = std::fs::write(&path, &json) {
            eprintln!("failed to write {}: {e}", path.display());
            std::process::exit(2);
        }
        let fills_path = path.with_extension("fills.csv");
        if let Err(e) = std::fs::write(&fills_path, fills_csv(&engine.exch.fills)) {
            eprintln!("failed to write {}: {e}", fills_path.display());
            std::process::exit(2);
        }
        eprintln!("wrote {} and {}", path.display(), fills_path.display());
    }
}
