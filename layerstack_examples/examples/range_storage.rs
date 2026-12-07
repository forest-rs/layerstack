// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Inspect a remote USDZ, fetch one mesh payload, and decode just its points.
//!
//! An in-process HTTP Range simulation serves a fixed archive. It copies each
//! response into a separate buffer so the client never retains the server's
//! archive allocation. Run with `cargo run -p layerstack_examples --example range_storage`.
//!
//! The host owns transport and resolves pending stage asset requests.
//! [`RangePackage`] verifies selected USDZ members, and retained USDC values
//! decode on demand. This package puts the root layer and payloads in simple
//! relative paths. General package resolution also needs to handle nested
//! packages and the anchor layer.
//!
//! Spec per AOUSD Core §9.7 (package resolution), §10.3.2.2 (payloads),
//! §16.3.9–§16.3.10 (USDC value payloads), and §16.4 (USDZ).

use std::error::Error;
use std::ops::Range;
use std::sync::{Arc, Mutex};

use layerstack::encoded_bytes::EncodedBytes;
use layerstack::{
    AssetResolveError, AssetResolver, AssetUse, EditTarget, InMemoryStore, Layer, LayerId,
    LayerOffset, ListPosition, LiveStage, LoadPolicy, NoAssets, Path, PathInterner,
    PayloadLoadRules, PropertySpec, PropertyType, Reference, ReferenceTarget, ResolvedAsset,
    StageOptions, Time, TokenInterner, Value, Variability,
};
use layerstack_io::usdc::{UsdcReadOptions, read_usdc_lazy, save_usdc};
use layerstack_io::usdz::range::{RangeLimits, RangePackage, RangeSource, RangeStats};
use layerstack_io::usdz::{PackageFile, read_usdz_ranges, write_usdz};
use layerstack_io::{IoError, IoErrorKind, Storage};
use layerstack_schemas::materialx::{PbrMaterialInputs, define_pbr_material};
use layerstack_schemas::usd_geom::{Mesh, Scope, Xform, XformableEdit};
use layerstack_schemas::usd_shade::MaterialBindingApi;
use layerstack_schemas::{
    BindingOptions, MaterialPurpose, Scene, SchemaEdit, XformCache, XformOpPrecision,
};

const ASSET_PATH: &str = "gallery.usdz";
const ASSET_URL: &str = "https://assets.example.invalid/gallery.usdz";
const ROOT_MEMBER: &str = "scene.usdc";
const ROOT_ID: LayerId = LayerId(1);
const MESH_ID: LayerId = LayerId(2);
const GRID_SIDE: u16 = 100;
const VERTEX_COUNT: i32 = (GRID_SIDE as i32) * (GRID_SIDE as i32);

#[derive(Default)]
struct TransferLog {
    ranges: Vec<Range<u64>>,
    full_gets: usize,
}

/// A single read-only archive served from an immutable snapshot.
struct HttpRangeStorage {
    archive: Arc<[u8]>,
    log: Arc<Mutex<TransferLog>>,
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
        let unsatisfiable =
            || IoError::new(IoErrorKind::Rejected, "HTTP 416 Range Not Satisfiable");
        let start = usize::try_from(range.start).map_err(|_| unsatisfiable())?;
        let end = usize::try_from(range.end).map_err(|_| unsatisfiable())?;
        let body = self.archive.get(start..end).ok_or_else(unsatisfiable)?;
        if !body.is_empty() {
            self.log
                .lock()
                .expect("transfer log lock")
                .ranges
                .push(range);
        }
        Ok(EncodedBytes::from(body))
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

struct MeshSpec {
    name: &'static str,
    offset: f64,
    slope: f32,
    color: [f32; 3],
}

const GALLERY: [MeshSpec; 4] = [
    MeshSpec {
        name: "Sculpture",
        offset: 0.0,
        slope: 0.5,
        color: [0.72, 0.45, 0.20],
    },
    MeshSpec {
        name: "Terrain",
        offset: 12.0,
        slope: 0.25,
        color: [0.24, 0.25, 0.27],
    },
    MeshSpec {
        name: "Canopy",
        offset: 24.0,
        slope: 1.0,
        color: [0.18, 0.44, 0.21],
    },
    MeshSpec {
        name: "Archway",
        offset: 36.0,
        slope: 0.125,
        color: [0.88, 0.86, 0.82],
    },
];

impl MeshSpec {
    fn prim(&self) -> String {
        format!("/World/{}", self.name)
    }

    fn material(&self) -> String {
        format!("/World/Looks/{}", self.name)
    }

    fn member(&self) -> String {
        format!("meshes/{}.usdc", self.name)
    }

    fn point(&self, x: u16, z: u16) -> [f32; 3] {
        let x = f32::from(x) * 0.125;
        [x, x * self.slope, f32::from(z) * 0.125]
    }

    fn extent(&self) -> [[f32; 3]; 2] {
        [self.point(0, 0), self.point(GRID_SIDE - 1, GRID_SIDE - 1)]
    }
}

fn save_layer(store: &InMemoryStore, id: LayerId) -> Result<Vec<u8>, Box<dyn Error>> {
    Ok(save_usdc(
        store.layer(id).expect("authored fixture layer"),
        store.tokens(),
        store.paths(),
    )?)
}

fn mesh_usdc(spec: &MeshSpec) -> Result<Vec<u8>, Box<dyn Error>> {
    let mut points = Vec::new();
    for z in 0..GRID_SIDE {
        for x in 0..GRID_SIDE {
            points.push(spec.point(x, z));
        }
    }
    let normal_length = (1.0 + spec.slope * spec.slope).sqrt();
    let normals = vec![[-spec.slope / normal_length, 1.0 / normal_length, 0.0]; points.len()];

    let side = i32::from(GRID_SIDE);
    let mut face_counts = Vec::new();
    let mut face_indices = Vec::new();
    for z in 0..side - 1 {
        for x in 0..side - 1 {
            let first = z * side + x;
            face_counts.push(4);
            face_indices.extend([first, first + side, first + side + 1, first + 1]);
        }
    }

    let mut store = InMemoryStore::default();
    store.insert_layer(Layer::new(MESH_ID));
    let options = StageOptions {
        schemas: Some(Arc::new(layerstack_schemas::openusd(store.tokens()))),
        ..StageOptions::default()
    };
    let mut live = LiveStage::compose(&mut store, MESH_ID, options);
    let prim = store.path("/Mesh");
    let mut edit = SchemaEdit::new(live.stage(), &mut store, EditTarget::for_layer(MESH_ID));
    let mesh = Mesh::define(&mut edit, prim)?;
    mesh.set_points_owned(&mut edit, points);
    mesh.set_normals_owned(&mut edit, normals);
    mesh.set_face_vertex_counts_owned(&mut edit, face_counts);
    mesh.set_face_vertex_indices_owned(&mut edit, face_indices);
    let tx = edit.finish();
    live.apply(&mut store, &tx)?;
    save_layer(&store, MESH_ID)
}

fn root_usdc() -> Result<Vec<u8>, Box<dyn Error>> {
    let mut store = InMemoryStore::default();
    let mut root = Layer::new(ROOT_ID);
    root.set_default_prim(Some(store.tokens().intern("World")));
    store.insert_layer(root);
    let options = StageOptions {
        schemas: Some(Arc::new(layerstack_schemas::openusd(store.tokens()))),
        load_rules: PayloadLoadRules::load_none(),
        ..StageOptions::default()
    };
    let mut live = LiveStage::compose(&mut store, ROOT_ID, options);
    let world = store.path("/World");
    let looks = store.path("/World/Looks");
    let payload_prim = store.path("/Mesh");
    let prim_paths = GALLERY.each_ref().map(|spec| store.path(&spec.prim()));
    let material_paths = GALLERY.each_ref().map(|spec| store.path(&spec.material()));

    let target = EditTarget::for_layer(ROOT_ID);
    let mut edit = SchemaEdit::new(live.stage(), &mut store, target.clone());
    Xform::define(&mut edit, world)?;
    Scope::define(&mut edit, looks)?;
    for ((spec, prim), material) in GALLERY.iter().zip(prim_paths).zip(material_paths) {
        let pbr = define_pbr_material(
            &mut edit,
            material,
            PbrMaterialInputs {
                base_color: spec.color,
                roughness: 0.5,
                metallic: 0.0,
                opacity: 1.0,
            },
        )?;
        Mesh::define(&mut edit, prim)?.set_extent(&mut edit, &spec.extent());
        XformableEdit::new(&edit, prim)?
            .expect("defined mesh is transformable")
            .add_translate_op(&mut edit, XformOpPrecision::Double)
            .expect("valid translate op")
            .set(&mut edit, [spec.offset, 0.0, 0.0])
            .expect("double translation matches the op");
        MaterialBindingApi::apply(&mut edit, prim)?.bind(
            &mut edit,
            pbr.material.path(),
            None,
            &MaterialPurpose::All,
        )?;
    }

    let mut tx = edit.finish();
    for (spec, prim) in GALLERY.iter().zip(prim_paths) {
        let vertex_count = store.property_path(&format!("{}.mesh:vertexCount", spec.prim()));
        let mut attribute =
            PropertySpec::typed_attribute(PropertyType::parse("int").expect("USD int type"));
        attribute.custom = true;
        attribute.variability = Variability::Uniform;
        attribute.default = Some(Value::Int(VERTEX_COUNT));
        tx.create_property(target.property(vertex_count), attribute);
        tx.add_payload(
            target.prim(prim),
            Reference::deferred(
                ROOT_ID,
                format!("./{}", spec.member()),
                ReferenceTarget::Prim(payload_prim),
                LayerOffset::IDENTITY,
            ),
            ListPosition::BackOfPrepend,
        );
    }
    live.apply(&mut store, &tx)?;
    save_layer(&store, ROOT_ID)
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
        log.ranges.len(),
        after.read_attempts,
        "transport and reader request counts agree"
    );
    let ranges = &log.ranges[before.read_attempts..after.read_attempts];
    let bytes = after.bytes_read - before.bytes_read;
    assert_eq!(
        ranges.iter().map(|r| r.end - r.start).sum::<u64>(),
        bytes,
        "transport and reader byte counts agree"
    );
    let percent = 100.0 * bytes as f64 / storage.archive.len() as f64;
    println!(
        "{label} fetched {bytes} bytes in {} requests ({percent:.2}% of archive)",
        ranges.len()
    );
    for range in ranges {
        // The HTTP Range header uses an inclusive end offset.
        println!(
            "  GET {ASSET_URL} Range: bytes={}-{}",
            range.start,
            range.end - 1
        );
    }
}

fn main() -> Result<(), Box<dyn Error>> {
    let root_bytes = root_usdc()?;
    let meshes = GALLERY
        .iter()
        .map(|spec| Ok((spec.member(), mesh_usdc(spec)?)))
        .collect::<Result<Vec<_>, Box<dyn Error>>>()?;
    let files = std::iter::once(PackageFile::new(ROOT_MEMBER, &root_bytes))
        .chain(
            meshes
                .iter()
                .map(|(name, bytes)| PackageFile::new(name, bytes)),
        )
        .collect::<Vec<_>>();
    let storage = HttpRangeStorage {
        archive: Arc::from(write_usdz(&files)?),
        log: Arc::default(),
    };
    println!("Published {ASSET_URL} ({} bytes)", storage.archive.len());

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
        root_stats.verification_bytes,
        root_bytes.len() as u64,
        "only the root member was verified"
    );
    assert!(
        root_stats.bytes_read < archive_size / 20,
        "root inspection uses under 5% of the fixture"
    );
    report_transfers(
        "Root inspection",
        RangeStats::default(),
        root_stats,
        &storage,
    );

    // Composition asks the host for the payload when the caller selects a prim.
    let spec = &GALLERY[0];
    let prim = store.path(&spec.prim());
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
    assert_eq!(
        pending.anchor, ROOT_ID,
        "the package root anchors the payload path"
    );
    assert_eq!(
        pending.asset_path,
        format!("./{}", meshes[0].0),
        "the request names the selected mesh member"
    );

    // The fixture's root is at the archive top level, so './' needs no rebasing.
    let member_path = pending
        .asset_path
        .strip_prefix("./")
        .expect("package-relative payload");
    let member = package.layer(member_path)?;
    let mesh_stats = package.stats();
    assert!(
        mesh_stats.bytes_read < archive_size / 2,
        "one payload uses under half the fixture"
    );
    assert_eq!(
        mesh_stats.verification_bytes - root_stats.verification_bytes,
        meshes[0].1.len() as u64,
        "only the selected mesh member was verified",
    );
    report_transfers("Selected payload", root_stats, mesh_stats, &storage);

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
    assert_eq!(
        after.decode_attempts, 1,
        "reading points issues a single decode"
    );
    assert_eq!(
        after.materialized_arrays, 1,
        "normals and topology remain encoded"
    );
    println!(
        "Read {}.points ({} vertices). Decoded {} of {} retained arrays ({} decoded bytes).",
        spec.prim(),
        points.len(),
        after.materialized_arrays,
        after.live_arrays,
        after.element_bytes
    );
    Ok(())
}
