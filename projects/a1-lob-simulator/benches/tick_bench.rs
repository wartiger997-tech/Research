//! Criterion micro-benchmarks for the tick hot path and full replay.
//!
//! Run with:
//!
//! ```text
//! cargo bench
//! ```

use criterion::{criterion_group, criterion_main, Criterion, Throughput};

use a1_lob_simulator::{
    generate, ConstantLatency, Engine, Exchange, FeeModel, L2Book, Periodic, RiskAdverseQueue,
    SampleConfig,
};

fn book(cfg: &SampleConfig) -> L2Book {
    L2Book::new(cfg.tick_size, 1.0, cfg.base_tick, cfg.max_tick)
}

fn bench_process_feed(c: &mut Criterion) {
    let cfg = SampleConfig::default();
    let ticks = generate(&cfg);
    let mut group = c.benchmark_group("process_feed");
    group.throughput(Throughput::Elements(ticks.len() as u64));
    group.bench_function("l2_depth_and_trades", |b| {
        let mut ex = Exchange::new(
            book(&cfg),
            ConstantLatency::new(0, 0),
            RiskAdverseQueue,
            FeeModel::new(0.0, 0.0),
            64,
        );
        b.iter(|| {
            for t in &ticks {
                ex.process_feed(std::hint::black_box(t));
            }
        });
    });
    group.finish();
}

fn bench_replay(c: &mut Criterion) {
    let cfg = SampleConfig::default();
    let ticks = generate(&cfg);
    let mut group = c.benchmark_group("replay");
    group.throughput(Throughput::Elements(ticks.len() as u64));
    group.bench_function("full_l2_replay", |b| {
        b.iter(|| {
            let mut engine = Engine::new(
                book(&cfg),
                ConstantLatency::new(5_000_000, 1_000_000),
                RiskAdverseQueue,
                FeeModel::new(0.0001, 0.0005),
                64,
                64,
            );
            let mut strategy = Periodic::new(50, 50, 3.0);
            engine.run(std::hint::black_box(&ticks), &mut strategy)
        });
    });
    group.finish();
}

criterion_group!(benches, bench_process_feed, bench_replay);
criterion_main!(benches);
