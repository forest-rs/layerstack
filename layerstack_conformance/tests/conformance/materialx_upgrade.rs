// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! `layerstack_mtlx` reads a `MaterialX` 1.38 document as the 1.39
//! document `MaterialX` 1.39.5's reader upgrades it to, the one OpenUSD's
//! usdMtlx translates.
//!
//! `scripts/materialx_upgrade_oracle.py` records, for each
//! `fixtures/materialx_upgrade/*.mtlx`, what the `MaterialX` Python
//! bindings read it as (`upgraded/`), its includes (`includes/`) written
//! inline. Each fixture, read with its includes
//! (`parse_mtlx_with_includes`), must read as the same document as its
//! upgraded copy, or fail where `MaterialX` fails, except where
//! `layerstack_mtlx` departs from `MaterialX` on purpose ([`DIVERGENT`]).

use std::path::{Path, PathBuf};

use layerstack_mtlx::{Included, MtlxDocument, MtlxOptions, parse_mtlx, parse_mtlx_with_includes};

/// The fixtures `layerstack_mtlx` reads otherwise than `MaterialX`, and
/// why: they must keep differing.
const DIVERGENT: [(&str, &str); 1] = [(
    "include_rewrites_139.mtlx",
    "MaterialX's 1.38 rules rewrite the included 1.39 elements; \
     layerstack_mtlx leaves them as they are",
)];

/// The fixture directory; under WASI the preopened crate directory's.
fn fixtures() -> PathBuf {
    if cfg!(target_os = "wasi") {
        return std::env::current_dir()
            .unwrap()
            .join("fixtures/materialx_upgrade");
    }
    layerstack_conformance::workspace_root()
        .join("layerstack_conformance/fixtures/materialx_upgrade")
}

/// The fixtures of `dir` that do not read as `MaterialX` reads them, with
/// the first lines where they differ.
fn mismatches(dir: &Path) -> Vec<String> {
    let mut names: Vec<_> = std::fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .filter(|name| name.ends_with(".mtlx"))
        .collect();
    names.sort();
    assert!(!names.is_empty(), "no fixtures in {}", dir.display());
    let mut failures = Vec::new();
    for name in names {
        let source = std::fs::read_to_string(dir.join(&name)).unwrap();
        let oracle = std::fs::read_to_string(dir.join("upgraded").join(&name)).unwrap();
        let ours = parse_mtlx_with_includes(&source, &MtlxOptions::default(), |include| {
            let text = std::fs::read_to_string(dir.join(include.href)).unwrap();
            Ok(Some(Included::new(include.href, text)))
        });
        if let Some(reason) = oracle.strip_prefix("UPGRADE FAILED: ") {
            if ours.is_ok() {
                failures.push(format!(
                    "{name}: MaterialX fails ({}), we read it",
                    reason.trim()
                ));
            }
            continue;
        }
        let mut ours = match ours {
            Ok(document) => document,
            Err(error) => {
                failures.push(format!("{name}: {error}"));
                continue;
            }
        };
        if ours.upgraded_from.as_deref() != Some("1.38") {
            failures.push(format!("{name}: not upgraded ({:?})", ours.upgraded_from));
        }
        ours.upgraded_from = None;
        // The oracle writes the included elements inline.
        ours.includes.clear();
        let mut theirs = parse_mtlx(&oracle).unwrap();
        // Read warnings name positions, which differ between the fixture
        // and MaterialX's rewriting of it.
        let warnings = |document: &MtlxDocument| document.diagnostics.len();
        if warnings(&ours) != warnings(&theirs) {
            failures.push(format!("{name}: warnings differ"));
        }
        ours.diagnostics.clear();
        theirs.diagnostics.clear();
        let divergent = DIVERGENT.iter().find(|(divergent, _)| *divergent == name);
        if let Some((_, why)) = divergent {
            if ours == theirs {
                failures.push(format!("{name}: reads as MaterialX reads it, though {why}"));
            }
            continue;
        }
        if ours != theirs {
            let ours = format!("{ours:#?}");
            let theirs = format!("{theirs:#?}");
            let diff: Vec<_> = ours
                .lines()
                .zip(theirs.lines())
                .enumerate()
                .filter(|(_, (a, b))| a != b)
                .take(6)
                .map(|(line, (a, b))| format!("  {line}: ours {a:?}\n  {line}: theirs {b:?}"))
                .collect();
            failures.push(format!("{name}:\n{}", diff.join("\n")));
        }
    }
    failures
}

#[test]
fn documents_upgrade_as_materialx_upgrades_them() {
    let failures = mismatches(&fixtures());
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
