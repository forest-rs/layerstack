// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Measure opening through the first composed default-time attribute.
//! See the wind tunnel README for the phase boundaries and run protocol.

use layerstack::{InMemoryStore, PopulationMask, StageOptions, Time, Value};
use layerstack_io::{
    Clock, Filesystem, ImportPolicy, LoadClock, LoadOptions, OpenOptions, StageDocument,
    UsdcArrayLoading, UsdcReadOptions,
};
use std::time::{Duration, Instant};

struct Timer(Instant);

impl Clock for Timer {
    fn now(&self) -> Duration {
        self.0.elapsed()
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let file = args.next().ok_or("expected a root file")?;
    let attribute = args.next().ok_or("expected a property path")?;
    let mode = args.next().ok_or("expected full, masked or demand")?;
    let masked = match mode.as_str() {
        "full" => false,
        "masked" | "demand" => true,
        _ => return Err("expected full, masked or demand".into()),
    };
    let (prim, _) = attribute
        .rsplit_once('.')
        .ok_or("expected a property path")?;
    let start = Instant::now();
    let path = std::fs::canonicalize(file)?;
    let storage = Filesystem::new(path.parent().ok_or("missing directory")?, [])?;
    let store = InMemoryStore::default();
    let stage = StageOptions {
        threads: 1,
        mask: masked.then(|| PopulationMask {
            include: vec![store.path(prim)],
        }),
        ..StageOptions::default()
    };
    let loading = LoadOptions {
        clock: Some(LoadClock::new(Timer(start))),
        import_policy: ImportPolicy::AllowRecovery,
        usdc: UsdcReadOptions {
            arrays: UsdcArrayLoading::Retained,
            ..Default::default()
        },
        ..Default::default()
    };
    let open = if mode == "demand" {
        StageDocument::open_on_demand
    } else {
        StageDocument::open
    };
    let doc = open(
        storage,
        path.to_str().ok_or("expected UTF-8 file name")?,
        OpenOptions {
            stage,
            loading,
            store: Some(store),
            ..OpenOptions::default()
        },
    )?;
    let opened = start.elapsed();
    let value = doc
        .view()
        .attribute(attribute.as_str())
        .ok_or("attribute absent")?
        .get(Time::Default)
        .ok_or("no composed value")?
        .value;
    let elapsed = start.elapsed();
    let report = doc.load_report();
    let decoding: Duration = report.reads.iter().map(|r| r.time.unwrap().own).sum();
    let composing: Duration = report
        .compositions
        .iter()
        .map(|c| c.time.unwrap().duration())
        .sum();
    let bytes: u64 = report.reads.iter().map(|r| r.bytes).sum();
    let specs: u64 = report.reads.iter().map(|r| r.prims).sum();
    let stage = doc.stage().stage();
    let work = stage.composition_work();
    let ms = |duration: Duration| duration.as_secs_f64() * 1000.;
    println!(
        "mode={mode} total_ms={:.4} decode_ms={:.4} compose_ms={:.4} lookup_ms={:.4} other_open_ms={:.4}",
        ms(elapsed),
        ms(decoding),
        ms(composing),
        ms(elapsed - opened),
        ms(opened.saturating_sub(decoding + composing))
    );
    println!(
        "reads={} bytes={bytes} specs={specs} rounds={} last_indexes={} last_reused={} last_nodes={} diagnostics={} failures={} composition_errors={}",
        report.reads.len(),
        report.compositions.len(),
        work.composed_prim_indexes,
        work.reused_prim_indexes,
        work.prim_index_nodes,
        report.diagnostics.len(),
        report.asset_failures.len(),
        stage.composition_errors().len()
    );
    match value {
        Value::Token(token) => println!("token={:?}", doc.store().tokens().resolve(token)),
        other => println!("value={other:?}"),
    }
    Ok(())
}
