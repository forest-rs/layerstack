// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Inspect a remote USDZ, fetch one mesh payload, and decode just its points.
//!
//! The host owns transport and resolves pending stage asset requests.
//! [`RangePackage`] verifies selected members, and retained USDC values decode
//! on demand. The archive has a root layer in a subdirectory so resolving its
//! payloads uses the authoring member as the anchor.
//!
//! The HTTP Range simulation serves a fixed archive and copies each response
//! into a separate buffer. It fails the first mesh body request so the host can
//! demonstrate retrying against the same archive. Run with
//! `cargo run -p layerstack_examples --example range_storage`.
//!
//! Spec per AOUSD Core §9.7 (package resolution), §10.3.2.2 (payloads),
//! §16.3.9–§16.3.10 (USDC value payloads), and §16.4 (USDZ).

#[path = "support/range_storage_fixture.rs"]
mod fixture;

use std::error::Error;
use std::ops::Range;
use std::sync::{Arc, Mutex};

use layerstack::asset::PackagePath;
use layerstack::encoded_bytes::EncodedBytes;
use layerstack::{
    AssetResolveError, AssetResolver, AssetUse, InMemoryStore, LayerId, LiveStage, LoadPolicy,
    NoAssets, Path, PathInterner, PayloadLoadRules, ResolvedAsset, StageOptions, Time,
    TokenInterner, Value,
};
use layerstack_io::usdc::{UsdcReadOptions, read_usdc_lazy};
use layerstack_io::usdz::range::{RangeError, RangeLimits, RangePackage, RangeSource, RangeStats};
use layerstack_io::usdz::read_usdz_ranges;
use layerstack_io::{IoError, IoErrorKind, Storage};
use layerstack_schemas::usd_geom::Mesh;
use layerstack_schemas::usd_shade::MaterialBindingApi;
use layerstack_schemas::{BindingOptions, MaterialPurpose, Scene, XformCache};

use fixture::{GALLERY, GRID_SIDE, MESH_ID, ROOT_ID, VERTEX_COUNT, build_gallery};

const ASSET_PATH: &str = "gallery.usdz";
const ASSET_URL: &str = "https://assets.example.invalid/gallery.usdz";

fn main() -> Result<(), Box<dyn Error>> {
    let gallery = build_gallery()?;
    let storage = HttpRangeStorage {
        archive: Arc::from(gallery.bytes),
        log: Arc::default(),
    };
    println!("Published {ASSET_URL} ({} bytes)", storage.archive.len());

    // Read the directory, then import the root with payload arcs deferred.
    let identifier = storage.identify(ASSET_PATH, None)?;
    let source = storage.open_ranges(&identifier)?;
    let mut package = RangePackage::open(source, RangeLimits::default())?;
    assert_eq!(
        package.members().count(),
        GALLERY.len() + 1,
        "directory lists the root and every payload"
    );
    assert_eq!(
        package.stats().verification_bytes,
        0,
        "only the directory is open"
    );

    let mut store = InMemoryStore::default();
    let root = read_usdz_ranges(
        &mut package,
        None,
        ROOT_ID,
        store.tokens(),
        store.paths(),
        &mut DeferPayloads,
        &[],
        UsdcReadOptions::default(),
    )?;
    assert!(!root.has_errors(), "{:?}", root.diagnostics);
    assert!(root.resolved_layers.is_empty(), "all payloads are deferred");
    let member_paths = root.member_paths;
    let root_member = &member_paths[&ROOT_ID];
    store.insert_layer(root.layer);

    let options = StageOptions {
        schemas: Some(Arc::new(layerstack_schemas::openusd(store.tokens()))),
        load_rules: PayloadLoadRules::load_none(),
        ..StageOptions::default()
    };
    let mut live = LiveStage::compose(&mut store, ROOT_ID, options);
    assert!(
        live.stage().asset_requests().is_empty(),
        "load rules keep payloads deferred"
    );
    inspect_gallery(&live, &store)?;
    let archive_size = storage.archive.len() as u64;
    let root_stats = package.stats();
    assert_eq!(
        root_stats.verification_bytes, gallery.root_size as u64,
        "only the root member was verified"
    );
    assert!(
        root_stats.bytes_read < archive_size / 20,
        "root inspection uses under 5% of the fixture"
    );
    report_transfers(
        &format!("Root inspection of {root_member}"),
        RangeStats::default(),
        root_stats,
        &storage,
    );

    // Composition asks the host for the payload when the caller selects a prim.
    let spec = &GALLERY[0];
    let prim_name = spec.prim();
    let prim = store.path(&prim_name);
    let change = live.load(&store, prim, LoadPolicy::WithoutDescendants);
    assert!(
        change.changed && change.refused.is_empty(),
        "the stage accepts the selected payload"
    );
    live.synchronize(&mut store);

    let [pending] = live.stage().asset_requests() else {
        panic!("expected exactly one pending payload");
    };
    let pending = pending.clone();
    assert_eq!(
        pending.used_by,
        AssetUse::Payload,
        "the selected asset is a payload"
    );
    assert_eq!(pending.prim, prim, "the selected prim requested this asset");

    // Resolve relative to the member identified by the stage's anchor layer.
    let authoring_member = &member_paths[&pending.anchor];
    let member_path = PackagePath::anchor_member(&pending.asset_path, authoring_member)
        .expect("the fixture authors a valid package-relative path");
    assert_eq!(
        member_path, gallery.selected_member,
        "the anchored path selects the mesh"
    );
    println!(
        "Payload pending for {prim_name}. {} from {authoring_member} resolves to {member_path}.",
        pending.asset_path
    );

    // The simulator fails the next response with the selected mesh's body size.
    // On this transient error the host leaves the request pending and retries
    // on the same fixed source. Other errors propagate to the caller.
    storage.fail_next_body_of_len(gallery.selected_size);
    let member = match package.layer(&member_path) {
        Err(RangeError::Source(error)) if error.kind == IoErrorKind::Unavailable => {
            let failed_stats = package.stats();
            assert_eq!(
                failed_stats.verification_bytes, root_stats.verification_bytes,
                "an unavailable body adds no CRC verification work"
            );
            assert_eq!(
                live.stage().asset_requests(),
                std::slice::from_ref(&pending),
                "the same payload remains pending after a temporary failure"
            );
            report_transfers("First payload attempt", root_stats, failed_stats, &storage);
            println!(
                "{prim_name} remains pending after {}. Retrying {member_path}.",
                error.kind.code()
            );
            let member = package.layer(&member_path)?;
            let retry_stats = package.stats();
            assert_eq!(
                retry_stats.read_attempts - failed_stats.read_attempts,
                1,
                "retry reuses the validated header and reads only the body"
            );
            assert_eq!(
                retry_stats.bytes_read - failed_stats.bytes_read,
                gallery.selected_size as u64,
                "the retry transfers the selected member body"
            );
            report_transfers("Payload retry", failed_stats, retry_stats, &storage);
            member
        }
        Err(error) => return Err(error.into()),
        Ok(_) => panic!("expected the simulated transient failure"),
    };

    let mesh_stats = package.stats();
    assert!(
        mesh_stats.bytes_read < archive_size / 2,
        "one payload uses under half the fixture"
    );
    assert_eq!(
        mesh_stats.verification_bytes - root_stats.verification_bytes,
        gallery.selected_size as u64,
        "only the selected mesh member was verified",
    );
    assert_eq!(
        member.path, member_path,
        "the verified body belongs to the requested member"
    );

    // This member is a leaf USDC layer. Preserve the encoded arrays and bind
    // the layer to the original stage request after accepting its diagnostics.
    let payload = read_usdc_lazy(
        member.bytes,
        MESH_ID,
        store.tokens(),
        store.paths(),
        &mut NoAssets,
    )?;
    assert!(
        payload.assembled.diagnostics.is_empty(),
        "{:?}",
        payload.assembled.diagnostics
    );
    store.insert_layer(payload.assembled.layer);
    store.insert_asset_layer(pending.anchor, &pending.asset_path, MESH_ID);
    live.synchronize(&mut store);
    assert!(
        live.stage().asset_requests().is_empty(),
        "binding the loaded layer satisfies the request"
    );

    println!("Payload {member_path} resolved for {prim_name}.");

    let before = payload.values.stats();
    assert_eq!(
        before.live_arrays, 4,
        "points, normals, and both topology arrays are retained"
    );
    assert_eq!(
        before.materialized_arrays, 0,
        "all four arrays are still encoded"
    );
    assert_eq!(
        before.decode_attempts, 0,
        "import and composition never demand array contents"
    );

    let scene = Scene::new(live.stage(), &store);
    let points = Mesh::get(&scene, prim)
        .expect("selected mesh")
        .try_points(Time::Default)?
        .expect("loaded points");
    assert_eq!(
        points.len(),
        usize::try_from(VERTEX_COUNT)?,
        "composed points match the authored vertex count"
    );
    for (x, z) in [
        (0, 0),
        (GRID_SIDE / 2, GRID_SIDE / 2),
        (GRID_SIDE - 1, GRID_SIDE - 1),
    ] {
        let index = usize::from(z) * usize::from(GRID_SIDE) + usize::from(x);
        assert_eq!(
            points[index],
            spec.point(x, z),
            "authored position at vertex ({x}, {z})"
        );
    }
    for sibling in &GALLERY[1..] {
        let mesh = Mesh::get(&scene, store.path(&sibling.prim())).expect("sibling mesh");
        assert!(
            mesh.try_points(Time::Default)?.is_none(),
            "{} is unloaded",
            sibling.name
        );
    }

    let after = payload.values.stats();
    report_transfers("Point query", mesh_stats, package.stats(), &storage);
    assert_eq!(
        after.decode_attempts, 1,
        "reading points issues a single decode"
    );
    assert_eq!(
        after.materialized_arrays, 1,
        "normals and topology remain encoded"
    );
    println!(
        "Read {prim_name}.points ({} vertices). Materialized {} of {} retained arrays ({} decode attempt, {} native element bytes).",
        points.len(),
        after.materialized_arrays,
        after.live_arrays,
        after.decode_attempts,
        after.element_bytes - before.element_bytes
    );
    Ok(())
}

fn inspect_gallery(live: &LiveStage, store: &InMemoryStore) -> Result<(), Box<dyn Error>> {
    let stage = live.stage();
    let scene = Scene::new(stage, store);
    let mut transforms = XformCache::new(Time::Default);
    let root = store
        .paths()
        .lookup(&Path::root())
        .expect("pseudo-root path");

    println!("Composed hierarchy with payloads unloaded");
    let mut mesh_count = 0;
    for path in stage.traverse(root).filter(|&path| path != root) {
        let prim = stage.prim(path, store).expect("traversed prim");
        let name = store.paths().display(path, store.tokens());
        let type_name = prim.type_name().unwrap_or("untyped");
        let Some(mesh) = Mesh::get(&scene, path) else {
            println!("  {name} [{type_name}]");
            continue;
        };

        let spec = GALLERY
            .iter()
            .find(|spec| spec.prim() == name)
            .expect("gallery mesh");
        let transform = transforms
            .local_to_world(&scene, path)
            .expect("mesh transform");
        let material = MaterialBindingApi::get(&scene, path)
            .expect("material binding")
            .compute_bound_material(&MaterialPurpose::All, BindingOptions::default())
            .material;
        let vertex_count = prim
            .attribute("mesh:vertexCount")
            .and_then(|attribute| attribute.get(Time::Default))
            .expect("authored vertex count")
            .value;
        let extent = mesh.extent().expect("authored local bounds");

        assert_eq!(
            transform[3],
            [spec.offset, 0.0, 0.0, 1.0],
            "{name} root translation"
        );
        assert_eq!(
            material,
            Some(store.path(&spec.material())),
            "{name} root material binding"
        );
        assert_eq!(
            vertex_count,
            Value::Int(VERTEX_COUNT),
            "{name} authored vertex count"
        );
        assert_eq!(extent.as_slice(), spec.extent(), "{name} local bounds");
        assert!(
            mesh.try_points(Time::Default)?.is_none(),
            "{name} is unloaded"
        );
        mesh_count += 1;

        let [x, y, z, _] = transform[3];
        println!(
            "  {name} [{type_name}] at ({x}, {y}, {z}), {} material, {VERTEX_COUNT} vertices, bounds {extent:?}",
            spec.material()
        );
    }
    assert_eq!(
        mesh_count,
        GALLERY.len(),
        "all meshes are visible before loading payloads"
    );
    Ok(())
}

fn report_transfers(
    label: &str,
    before: RangeStats,
    after: RangeStats,
    storage: &HttpRangeStorage,
) {
    let log = storage.log.lock().expect("transfer log lock");
    assert_eq!(log.full_gets, 0, "the client used only range requests");
    assert_eq!(
        log.reads.len(),
        after.read_attempts,
        "transport and reader attempt counts agree"
    );
    let reads = &log.reads[before.read_attempts..after.read_attempts];
    let bytes = after.bytes_read - before.bytes_read;
    assert_eq!(
        reads
            .iter()
            .filter_map(|read| read.result.ok())
            .sum::<usize>() as u64,
        bytes,
        "transport and reader delivered byte counts agree"
    );
    let failed = reads.iter().filter(|read| read.result.is_err()).count();
    let verified = after.verification_bytes - before.verification_bytes;
    let percent = 100.0 * bytes as f64 / storage.archive.len() as f64;
    println!(
        "{label}: {bytes} bytes transferred ({percent:.2}% of archive), {verified} bytes CRC-verified, {} range attempts ({failed} failed)",
        reads.len()
    );
    for read in reads {
        let outcome = match read.result {
            Ok(bytes) => format!("{bytes} bytes delivered"),
            Err(kind) => kind.code().to_owned(),
        };
        if read.range.is_empty() {
            println!("  Range {:?}: {outcome}", read.range);
        } else {
            // HTTP Range uses an inclusive end offset.
            println!(
                "  GET {ASSET_URL} Range: bytes={}-{}: {outcome}",
                read.range.start,
                read.range.end - 1
            );
        }
    }
}

#[derive(Default)]
struct TransferLog {
    reads: Vec<RangeRead>,
    unavailable_body_len: Option<usize>,
    full_gets: usize,
}

struct RangeRead {
    range: Range<u64>,
    result: Result<usize, IoErrorKind>,
}

/// A single read-only archive served from an immutable snapshot.
struct HttpRangeStorage {
    archive: Arc<[u8]>,
    log: Arc<Mutex<TransferLog>>,
}

impl HttpRangeStorage {
    fn fail_next_body_of_len(&self, len: usize) {
        self.log
            .lock()
            .expect("transfer log lock")
            .unavailable_body_len = Some(len);
    }
}

impl Storage for HttpRangeStorage {
    fn identify(&self, asset: &str, _anchor: Option<&str>) -> Result<String, IoError> {
        match asset {
            ASSET_PATH | ASSET_URL => Ok(ASSET_URL.to_owned()),
            _ => Err(IoError::new(IoErrorKind::NotFound, asset)),
        }
    }

    fn read(&self, _identifier: &str) -> Result<Vec<u8>, IoError> {
        self.log.lock().expect("transfer log lock").full_gets += 1;
        Err(IoError::new(
            IoErrorKind::Unsupported,
            "this endpoint requires a byte range",
        ))
    }

    fn open_ranges(
        &self,
        identifier: &str,
    ) -> Result<Arc<dyn RangeSource<Error = IoError> + Send + Sync>, IoError> {
        if identifier != ASSET_URL {
            return Err(IoError::new(IoErrorKind::NotFound, identifier));
        }
        Ok(Arc::new(HttpRangeSource {
            archive: Arc::clone(&self.archive),
            log: Arc::clone(&self.log),
        }))
    }

    fn write(&mut self, _identifier: &str, _bytes: &[u8]) -> Result<(), IoError> {
        Err(IoError::new(IoErrorKind::ReadOnly, "published archive"))
    }
}

struct HttpRangeSource {
    archive: Arc<[u8]>,
    log: Arc<Mutex<TransferLog>>,
}

impl RangeSource for HttpRangeSource {
    type Error = IoError;

    fn byte_len(&self) -> u64 {
        self.archive.len() as u64
    }

    fn read_range(&self, range: Range<u64>) -> Result<EncodedBytes, Self::Error> {
        let bounds = usize::try_from(range.start)
            .ok()
            .zip(usize::try_from(range.end).ok());
        let body = bounds.and_then(|(start, end)| self.archive.get(start..end));
        let mut log = self.log.lock().expect("transfer log lock");
        let response = match body {
            None => Err(IoError::new(
                IoErrorKind::Rejected,
                "HTTP 416 Range Not Satisfiable",
            )),
            Some(body) if log.unavailable_body_len == Some(body.len()) => {
                log.unavailable_body_len = None;
                Err(IoError::new(
                    IoErrorKind::Unavailable,
                    "HTTP 503 Service Unavailable",
                ))
            }
            Some(body) => Ok(body),
        };
        log.reads.push(RangeRead {
            range,
            result: response
                .as_ref()
                .map(|body| body.len())
                .map_err(|error| error.kind),
        });
        drop(log);
        Ok(EncodedBytes::from(response?))
    }
}

/// Keep the four payload arcs for composition to request after root import.
struct DeferPayloads;

impl AssetResolver for DeferPayloads {
    fn resolve(
        &mut self,
        asset: &str,
        anchor: Option<LayerId>,
        tokens: &TokenInterner,
        paths: &PathInterner,
    ) -> Result<ResolvedAsset, AssetResolveError> {
        NoAssets.resolve(asset, anchor, tokens, paths)
    }

    fn resolved_path(&self, _id: LayerId) -> Option<&str> {
        None
    }

    fn defers_payload(&self, _asset_path: &str) -> bool {
        true
    }
}
