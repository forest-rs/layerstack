// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! `.mtlx` documents opened as layers read their `<xi:include>`s as
//! OpenUSD's usdMtlx reads them, on the fixtures of its
//! `testUsdMtlxFileFormat` (`pxr/usd/usdMtlx/testenv`).
//!
//! The usd-core wheel has no usdMtlx, so the oracle is the test's own
//! baselines: `include/Include.mtlx`, which includes `Looks/Looks.mtlx`,
//! which includes `SimpleSrf.mtlx` beside it, has the baseline
//! `Looks.mtlx` has (`baseline/Include.usda` and `baseline/Looks.usda` are
//! the same file), and `LocalCustomNodes.mtlx` matches the definition its
//! include declares (`baseline/LocalCustomNodes.usda`). Runs with
//! `LAYERSTACK_OPENUSD_SOURCE` naming an OpenUSD 26.11 checkout.

use std::path::PathBuf;
use std::sync::Arc;

use layerstack::Time;
use layerstack_io::usda::save::save_usda;
use layerstack_io::{FileFormats, Filesystem, IoError, OpenOptions, StageDocument};
use layerstack_mtlx::MtlxFileFormat;

/// The fixture directory, or `None` (skipping).
fn testenv() -> Option<PathBuf> {
    let Some(source) = std::env::var_os("LAYERSTACK_OPENUSD_SOURCE").map(PathBuf::from) else {
        eprintln!("skipped: set LAYERSTACK_OPENUSD_SOURCE to an OpenUSD 26.11 checkout");
        return None;
    };
    let dir = source.join("pxr/usd/usdMtlx/testenv/testUsdMtlxFileFormat.testenv");
    assert!(dir.is_dir(), "{} is not a directory", dir.display());
    Some(dir)
}

fn open(dir: &PathBuf, file: &str) -> Result<StageDocument<Filesystem>, IoError> {
    let mut options = OpenOptions::default();
    options.loading.formats = FileFormats::default()
        .with(Arc::new(MtlxFileFormat::new()))
        .unwrap();
    StageDocument::open(Filesystem::new(dir, [])?, file, options)
}

/// The root layer of `doc` as USDA.
fn usda(doc: &StageDocument<Filesystem>) -> String {
    let store = doc.store();
    save_usda(
        store.layer(doc.root_layer_id()).unwrap(),
        store.tokens(),
        store.paths(),
    )
    .unwrap()
}

#[test]
fn nested_includes_read_into_one_layer() {
    let Some(dir) = testenv() else { return };
    let include = open(&dir, "include/Include.mtlx").unwrap();
    let looks = open(&dir, "Looks.mtlx").unwrap();
    assert_eq!(include.load_report().layers, [include.root_layer_id()]);
    assert_eq!(usda(&include), usda(&looks));
    let read: Vec<String> = include
        .external_asset_dependencies(include.root_layer_id())
        .iter()
        .map(|dependency| {
            let identifier = PathBuf::from(dependency.identifier.as_deref().unwrap());
            let relative = identifier.strip_prefix(&dir).unwrap();
            relative.to_str().unwrap().replace('\\', "/")
        })
        .collect();
    assert_eq!(
        read,
        ["include/Looks/Looks.mtlx", "include/Looks/SimpleSrf.mtlx"]
    );
}

#[test]
fn included_definitions_match_their_nodes() {
    let Some(dir) = testenv() else { return };
    let doc = open(&dir, "LocalCustomNodes.mtlx").unwrap();
    let view = doc.view();
    let token = |path: &str| {
        view.attribute(path)
            .and_then(|attribute| attribute.value::<layerstack::TokenId>(Time::Default))
            .map(|token| doc.store().tokens().resolve(token).to_string())
    };
    assert_eq!(
        token(
            "/MaterialX/Materials/TexcoordMaterial/texcoordSurface.info:mtlx:sourceAsset:subIdentifier"
        )
        .as_deref(),
        Some("ND_checker_surface")
    );
    assert_eq!(
        token("/MaterialX/NodeGraphs/ND_checker_surface/surface.info:id").as_deref(),
        Some("ND_UsdPreviewSurface_surfaceshader")
    );
}
