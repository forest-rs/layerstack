// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Count the populated stage without materializing its geometry.

use std::{
    collections::BTreeMap,
    ffi::OsString,
    io::{self, Write},
};

use layerstack::Path;

use super::{
    json_string,
    query::{self, Arguments},
    stage::{self, QueryError},
};

const HELP: &str = "\
Usage: layerstack stats [--json] [--unloaded] STAGE

Summarize the populated namespace, including inactive roots, and count native
instance roots, proxy descendants, and prototypes separately. The pseudo-root
is excluded. --unloaded excludes payload content. USDC arrays stay encoded.
";

struct Stats {
    stage: String,
    payloads: &'static str,
    layers: usize,
    prims: usize,
    inactive: usize,
    instances: usize,
    proxies: usize,
    prototypes: usize,
    prototype_prims: usize,
    retained_arrays: usize,
    materialized_arrays: usize,
    by_type: BTreeMap<String, usize>,
}

pub(super) fn run(
    args: impl Iterator<Item = OsString>,
    out: &mut impl Write,
) -> Result<u8, String> {
    query::run_report(
        args,
        out,
        HELP,
        &[],
        &["--unloaded"],
        collect,
        |out, stats, json| {
            if json {
                write_json(out, stats)?;
            } else {
                write_text(out, stats)?;
            }
            Ok(0)
        },
    )
}

fn collect(args: Arguments) -> Result<Stats, QueryError> {
    let [root] = args.positional.as_slice() else {
        return Err(QueryError("usage", "expected STAGE".into()));
    };
    let unloaded = args.switch("--unloaded");
    let doc = stage::open_hierarchy(root, unloaded)?;
    let stage = doc.stage().stage();
    let store = doc.store();
    let pseudo_root = store
        .paths()
        .lookup(&Path::root())
        .expect("stage has a pseudo-root");
    let layers = store.layer_ids();

    let mut stats = Stats {
        stage: root.clone(),
        payloads: if unloaded { "unloaded" } else { "loaded" },
        layers: layers.len(),
        prims: 0,
        inactive: 0,
        instances: 0,
        proxies: 0,
        prototypes: 0,
        prototype_prims: 0,
        retained_arrays: 0,
        materialized_arrays: 0,
        by_type: BTreeMap::new(),
    };
    // AOUSD Core §11.3.1. Count actual populated occurrences, with storage
    // shared by different instances reported through the prototype inventory.
    for path in stage
        .traverse_all(pseudo_root)
        .filter(|path| *path != pseudo_root)
    {
        let prim = doc
            .view()
            .prim(path)
            .expect("traversal yields populated prims");
        stats.prims += 1;
        stats.inactive += usize::from(!prim.is_active());
        stats.instances += usize::from(prim.is_instance());
        stats.proxies += usize::from(prim.is_instance_proxy());
        *stats
            .by_type
            .entry(prim.type_name().unwrap_or("").to_owned())
            .or_default() += 1;
    }
    for prototype in stage.prototypes() {
        stats.prototypes += 1;
        stats.prototype_prims += prototype.prims().len();
    }
    for id in layers {
        if let Some(values) = doc.retained_values(id) {
            let values = values.stats();
            stats.retained_arrays += values.live_arrays;
            stats.materialized_arrays += values.materialized_arrays;
        }
    }
    Ok(stats)
}

impl Stats {
    fn counts(&self) -> [(&'static str, usize); 9] {
        [
            ("layers", self.layers),
            ("prims", self.prims),
            ("inactivePrims", self.inactive),
            ("instances", self.instances),
            ("instanceProxies", self.proxies),
            ("prototypes", self.prototypes),
            ("prototypePrims", self.prototype_prims),
            ("retainedArrays", self.retained_arrays),
            ("materializedArrays", self.materialized_arrays),
        ]
    }
}

fn write_text(out: &mut impl Write, stats: &Stats) -> io::Result<()> {
    writeln!(out, "stage={}  payloads={}", stats.stage, stats.payloads)?;
    for (name, value) in stats.counts() {
        writeln!(out, "{name} {value}")?;
    }
    for (name, count) in &stats.by_type {
        let name = if name.is_empty() { "(untyped)" } else { name };
        writeln!(out, "type {name} {count}")?;
    }
    Ok(())
}

fn write_json(out: &mut impl Write, stats: &Stats) -> io::Result<()> {
    out.write_all(b"{\"stage\":")?;
    json_string(out, Some(&stats.stage))?;
    write!(out, ",\"payloads\":\"{}\"", stats.payloads)?;
    for (name, value) in stats.counts() {
        write!(out, ",\"{name}\":{value}")?;
    }
    out.write_all(b",\"primsByType\":{")?;
    for (i, (name, count)) in stats.by_type.iter().enumerate() {
        if i > 0 {
            out.write_all(b",")?;
        }
        json_string(out, Some(name))?;
        write!(out, ":{count}")?;
    }
    writeln!(out, "}}}}")
}
