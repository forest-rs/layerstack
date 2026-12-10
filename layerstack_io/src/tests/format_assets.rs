// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! A registered format reads the other files its source names
//! ([`FormatSource::read_asset`]) through the document's storage: each
//! anchored to the file naming it, recorded as the layer's dependency,
//! resolved and checked again on reload, and asked for, as the source
//! itself is, when storage cannot supply it yet.

use super::*;
use layerstack::{AssetUse, PrimSpec, PropertySpec, PropertyType, ReadOnlyReason, Time, Value};

/// A layer of root prims listed by its source and the files it includes,
/// one line each: `prim <name> <value>` defines `/<name>` with an `int
/// value`; `include <path>` reads the file `path` names, anchored to the
/// file with the line; `optional <path>` does too, and leaves out a file
/// it cannot read. An include not supplied yet does not stop the read, so
/// that it asks for every one of them at once.
#[derive(Debug)]
struct Bundle;

impl Bundle {
    fn lines(
        source: &FormatSource<'_>,
        text: &[u8],
        anchor: Option<AssetAnchor>,
        layer: &mut Layer,
    ) -> Result<(), IoError> {
        let text = core::str::from_utf8(text).map_err(|_| source.rejected("not text"))?;
        let mut unavailable = None;
        for line in text.lines() {
            let (word, rest) = line.split_once(' ').unwrap_or((line, ""));
            match word {
                "include" => match source.read_asset(rest, anchor) {
                    Ok(asset) => {
                        if let Err(error) =
                            Self::lines(source, &asset.bytes, Some(asset.anchor), layer)
                        {
                            if error.kind != IoErrorKind::Unavailable {
                                return Err(error);
                            }
                            unavailable.get_or_insert(error);
                        }
                    }
                    Err(error) if error.kind == IoErrorKind::Unavailable => {
                        unavailable.get_or_insert(error);
                    }
                    Err(error) => return Err(error),
                },
                "optional" => {
                    if let Ok(asset) = source.read_asset(rest, anchor) {
                        Self::lines(source, &asset.bytes, Some(asset.anchor), layer)?;
                    }
                }
                "prim" => {
                    let (name, value) = rest.split_once(' ').unwrap_or((rest, "0"));
                    let value: i32 = value.parse().map_err(|_| source.rejected("bad value"))?;
                    layer.define_prim(
                        source.path(&format!("/{name}"))?,
                        PrimSpec::def().with_property(
                            source.token("value"),
                            PropertySpec::typed_attribute(PropertyType::parse("int").unwrap())
                                .with_default(Value::Int(value)),
                        ),
                        source.paths,
                    );
                }
                _ => {}
            }
        }
        unavailable.map_or(Ok(()), Err)
    }
}

impl FileFormat for Bundle {
    fn name(&self) -> &str {
        "bundle"
    }
    fn extensions(&self) -> &[&str] {
        &["bundle"]
    }
    fn read(&self, source: &FormatSource<'_>) -> Result<Layer, IoError> {
        let mut layer = Layer::new(source.layer);
        Self::lines(source, source.bytes.unwrap_or_default(), None, &mut layer)?;
        Ok(layer)
    }
}

/// A host's files: a path starting `./` or `../` anchors to its anchor's
/// directory; another to the first of the anchor's directory, the
/// `search` directories and the root holding it, else the anchor's; a file not supplied
/// is unavailable, one confirmed absent not found, one `failing` fails to
/// read, and one `unresolved` cannot be resolved yet. With `versions`,
/// each file reports a version naming its bytes. A source released is
/// gone until supplied again, as a host releases one.
#[derive(Debug, Default)]
struct Files {
    files: BTreeMap<String, Vec<u8>>,
    absent: SortedSet<String>,
    failing: SortedSet<String>,
    unresolved: SortedSet<String>,
    search: Vec<String>,
    versions: bool,
    releases: bool,
    reads: Reads,
}

impl Files {
    fn with(files: &[(&str, &str)]) -> Self {
        let mut storage = Self::default();
        for (identifier, text) in files {
            storage.supply(identifier, text);
        }
        storage
    }
    fn supply(&mut self, identifier: &str, text: &str) {
        self.absent.remove(identifier);
        self.files
            .insert(identifier.into(), text.as_bytes().to_vec());
    }
    fn remove(&mut self, identifier: &str) {
        self.files.remove(identifier);
        self.absent.insert(identifier.into());
    }
}

/// `asset` anchored to the directory `directory`, `.` and `..` resolved.
fn join(directory: &str, asset: &str) -> String {
    let mut parts: Vec<&str> = directory.split('/').filter(|p| !p.is_empty()).collect();
    for part in asset.trim_start_matches('/').split('/') {
        match part {
            "." | "" => {}
            ".." => {
                parts.pop();
            }
            part => parts.push(part),
        }
    }
    parts.join("/")
}

impl Storage for Files {
    fn identify(&self, asset: &str, anchor: Option<&str>) -> Result<String, IoError> {
        if self.unresolved.contains(asset) {
            return Err(IoError::new(IoErrorKind::Unavailable, "not resolved yet").at(asset));
        }
        let directory = anchor
            .filter(|_| !asset.starts_with('/'))
            .and_then(|anchor| anchor.rsplit_once('/'))
            .map_or("", |(directory, _)| directory);
        let anchored = join(directory, asset);
        if asset.starts_with("./") || asset.starts_with("../") || asset.starts_with('/') {
            return Ok(anchored);
        }
        let found = core::iter::once(anchored.clone())
            .chain(self.search.iter().map(|search| join(search, asset)))
            .chain(core::iter::once(join("", asset)))
            .find(|candidate| self.files.contains_key(candidate));
        Ok(found.unwrap_or(anchored))
    }
    fn read(&self, identifier: &str) -> Result<Vec<u8>, IoError> {
        self.reads.push(identifier.into());
        if let Some(bytes) = self.files.get(identifier) {
            return Ok(bytes.clone());
        }
        let kind = if self.absent.contains(identifier) {
            IoErrorKind::NotFound
        } else if self.failing.contains(identifier) {
            IoErrorKind::Storage
        } else {
            IoErrorKind::Unavailable
        };
        Err(IoError::new(kind, format!("{identifier} not supplied")))
    }
    fn version(&self, identifier: &str) -> Result<Option<SourceVersion>, IoError> {
        Ok(self
            .versions
            .then(|| {
                self.files
                    .get(identifier)
                    .map(|b| SourceVersion::of_bytes(b))
            })
            .flatten())
    }
    fn release_source(&mut self, identifier: &str) {
        if self.releases {
            self.files.remove(identifier);
        }
    }
    fn write(&mut self, identifier: &str, bytes: &[u8]) -> Result<(), IoError> {
        self.files.insert(identifier.into(), bytes.to_vec());
        Ok(())
    }
}

fn options(threads: usize) -> OpenOptions {
    OpenOptions {
        stage: StageOptions {
            threads,
            ..Default::default()
        },
        loading: LoadOptions {
            formats: FileFormats::default().with(Arc::new(Bundle)).unwrap(),
            ..Default::default()
        },
        ..OpenOptions::default()
    }
}

fn open(files: Files, root: &str) -> Result<StageDocument<Files>, IoError> {
    StageDocument::open(files, root, options(1))
}

fn value(doc: &StageDocument<Files>, prim: &str) -> Option<i32> {
    doc.view()
        .attribute(&format!("/{prim}.value"))
        .and_then(|a| a.value::<i32>(Time::Default))
}

/// Each dependency of `layer` as `identifier <- asset path @ anchor`, and
/// the error kind of one not read.
fn dependencies(doc: &StageDocument<Files>, layer: LayerId) -> Vec<String> {
    doc.external_asset_dependencies(layer)
        .iter()
        .map(|dependency| {
            format!(
                "{} <- {} @ {}{}",
                dependency.identifier.as_deref().unwrap_or("?"),
                dependency.asset_path,
                dependency.anchor.as_deref().unwrap_or("source"),
                dependency
                    .error
                    .map(|kind| format!(" ({})", kind.code()))
                    .unwrap_or_default(),
            )
        })
        .collect()
}

/// What `doc` asks for: identifier, asset path, use and anchor.
fn wanted(doc: &StageDocument<Files>) -> Vec<(String, String, AssetUse, LayerId)> {
    doc.unavailable_assets()
        .into_iter()
        .map(|asset| {
            (
                asset.identifier,
                asset.asset_path,
                asset.used_by,
                asset.anchor,
            )
        })
        .collect()
}

const NESTED: &[(&str, &str)] = &[
    (
        "looks/scene.bundle",
        "prim Own 1\ninclude parts/a.part\ninclude parts/b.part\n",
    ),
    ("looks/parts/a.part", "prim A 2\ninclude b.part\n"),
    (
        "looks/parts/b.part",
        "prim B 3\ninclude ../../shared/c.part\n",
    ),
    ("shared/c.part", "prim C 4\n"),
];

#[test]
fn included_files_build_one_layer_and_are_its_dependencies() {
    let doc = open(Files::with(NESTED), "looks/scene.bundle").unwrap();
    let root = doc.root_layer_id();
    assert_eq!(doc.load_report().layers, [root]);
    for (prim, expected) in [("Own", 1), ("A", 2), ("B", 3), ("C", 4)] {
        assert_eq!(value(&doc, prim), Some(expected), "{prim}");
    }
    // Each nested path anchors to the file naming it, and each path and
    // anchor asked for is recorded: `b.part`, included twice, under both.
    assert_eq!(
        dependencies(&doc, root),
        [
            "looks/parts/a.part <- parts/a.part @ source",
            "looks/parts/b.part <- b.part @ looks/parts/a.part",
            "shared/c.part <- ../../shared/c.part @ looks/parts/b.part",
            "looks/parts/b.part <- parts/b.part @ source",
        ]
    );
    // Its bytes are read once.
    let reads: Vec<String> = doc.storage().reads.iter().collect();
    assert_eq!(
        reads,
        [
            "looks/scene.bundle",
            "looks/parts/a.part",
            "looks/parts/b.part",
            "shared/c.part"
        ]
    );
    // A layer read from its source alone has none.
    let plain = open(Files::with(&[("p.bundle", "prim P 1\n")]), "p.bundle").unwrap();
    assert!(
        plain
            .external_asset_dependencies(plain.root_layer_id())
            .is_empty()
    );
}

#[test]
fn threads_record_what_one_thread_records() {
    let mut docs = Vec::new();
    for threads in [1, 4] {
        let mut files = Files::with(NESTED);
        files.supply(
            "root.usda",
            "#usda 1.0\n(\n    subLayers = [@looks/scene.bundle@, @other.bundle@]\n)\n",
        );
        files.supply("other.bundle", "include shared/c.part\nprim O 5\n");
        docs.push(StageDocument::open(files, "root.usda", options(threads)).unwrap());
    }
    let record = |doc: &StageDocument<Files>| -> Vec<(String, Vec<String>)> {
        doc.load_report()
            .layers
            .iter()
            .map(|&id| (doc.identifier(id).unwrap().into(), dependencies(doc, id)))
            .collect()
    };
    assert_eq!(record(&docs[0]), record(&docs[1]));
    assert_eq!(value(&docs[1], "O"), Some(5));
    assert_eq!(value(&docs[1], "C"), Some(4));
}

#[test]
fn cycles_and_depth_reject_the_layer() {
    let cycle = Files::with(&[
        ("a.bundle", "include parts/x.part\n"),
        ("parts/x.part", "include y.part\n"),
        ("parts/y.part", "include x.part\n"),
    ]);
    let error = open(cycle, "a.bundle").unwrap_err();
    assert_eq!(error.kind, IoErrorKind::Rejected);
    assert_eq!(
        error.message,
        "`parts/x.part` is read through itself: `a.bundle` -> `parts/x.part` -> `parts/y.part` -> `parts/x.part`"
    );
    // The source itself is in every chain.
    let itself = Files::with(&[("a.bundle", "include ./a.bundle\n")]);
    assert_eq!(
        open(itself, "a.bundle").unwrap_err().kind,
        IoErrorKind::Rejected
    );
    // A chain deeper than the limit fails, however it ends.
    let mut deep = vec![(String::from("a.bundle"), String::from("include d0.part\n"))];
    for depth in 0..=format::MAX_ASSET_DEPTH {
        deep.push((
            format!("d{depth}.part"),
            format!("include d{}.part\n", depth + 1),
        ));
    }
    let deep: Vec<(&str, &str)> = deep.iter().map(|(a, b)| (a.as_str(), b.as_str())).collect();
    let error = open(Files::with(&deep), "a.bundle").unwrap_err();
    assert_eq!(error.kind, IoErrorKind::LimitExceeded);
}

/// A format reading `a.part` and `b.part` from its source first, then
/// following `a -> b -> a`, and a chain as deep as the limit through files
/// it read already.
#[derive(Debug)]
struct Prereads;

impl FileFormat for Prereads {
    fn name(&self) -> &str {
        "prereads"
    }
    fn extensions(&self) -> &[&str] {
        &["prereads"]
    }
    fn read(&self, source: &FormatSource<'_>) -> Result<Layer, IoError> {
        let a = source.read_asset("a.part", None)?;
        source.read_asset("b.part", None)?;
        // Each occurrence carries its own chain, the bytes read once.
        let b = source.read_asset("b.part", Some(a.anchor))?;
        let error = source.read_asset("a.part", Some(b.anchor)).unwrap_err();
        assert_eq!(error.kind, IoErrorKind::Rejected, "{error}");
        assert_eq!(
            error.message,
            "`a.part` is read through itself: `p.prereads` -> `a.part` -> `b.part` -> `a.part`"
        );
        let mut at = source.read_asset("c.part", None)?;
        let mut depth = 1;
        loop {
            let path = if depth % 2 == 0 { "c.part" } else { "d.part" };
            match source.read_asset(path, Some(at.anchor)) {
                Ok(next) => {
                    at = next;
                    depth += 1;
                }
                Err(error) if error.kind == IoErrorKind::Rejected => break,
                Err(error) => {
                    assert_eq!(error.kind, IoErrorKind::LimitExceeded);
                    break;
                }
            }
        }
        // `c -> d -> c` is a cycle before it is too deep.
        assert_eq!(depth, 2);
        Ok(Layer::new(source.layer))
    }
}

#[test]
fn an_asset_read_before_keeps_no_chain_of_its_own() {
    let mut options = options(1);
    options.loading.formats = FileFormats::default().with(Arc::new(Prereads)).unwrap();
    let files = Files::with(&[
        ("p.prereads", ""),
        ("a.part", ""),
        ("b.part", ""),
        ("c.part", ""),
        ("d.part", ""),
    ]);
    let doc = StageDocument::open(files, "p.prereads", options).unwrap();
    assert_eq!(
        doc.storage()
            .reads
            .iter()
            .filter(|read| read == "a.part")
            .count(),
        1
    );
}

#[test]
fn paths_a_read_cannot_use_are_rejected() {
    #[derive(Debug)]
    struct Probe;
    impl FileFormat for Probe {
        fn name(&self) -> &str {
            "probe"
        }
        fn extensions(&self) -> &[&str] {
            &["probe"]
        }
        fn read(&self, source: &FormatSource<'_>) -> Result<Layer, IoError> {
            let kind = |path: &str| source.read_asset(path, None).unwrap_err().kind;
            assert_eq!(kind("x.part:SDF_FORMAT_ARGS:a=1"), IoErrorKind::Rejected);
            assert_eq!(kind("pack.usdz[x.part]"), IoErrorKind::Unsupported);
            let asset = source.read_asset("x.part", None).unwrap();
            assert_eq!(asset.identifier, "dir/x.part");
            Ok(Layer::new(source.layer))
        }
    }
    let mut options = options(1);
    options.loading.formats = FileFormats::default().with(Arc::new(Probe)).unwrap();
    let files = Files::with(&[("dir/p.probe", ""), ("dir/x.part", "")]);
    let doc = StageDocument::open(files, "dir/p.probe", options).unwrap();
    assert_eq!(
        doc.external_asset_dependencies(doc.root_layer_id()).len(),
        1
    );
}

#[test]
fn a_missing_include_is_a_missing_layer_and_an_optional_one_a_dependency() {
    let mut files = Files::with(&[
        (
            "root.usda",
            "#usda 1.0\ndef \"R\" (prepend references = @needs.bundle@</N>) {}\n",
        ),
        ("needs.bundle", "prim N 1\ninclude gone.part\n"),
    ]);
    files.absent.insert("gone.part".into());
    // Strict import keeps it: a missing dependency is not a rejection.
    let doc = open(files, "root.usda").unwrap();
    let status = doc.asset_status();
    assert!(status.unavailable.is_empty());
    let unresolved: Vec<(String, Option<String>, Option<IoErrorKind>)> = status
        .unresolved
        .into_iter()
        .map(|asset| (asset.asset_path, asset.identifier, asset.reason))
        .collect();
    assert_eq!(
        unresolved,
        [(
            String::from("needs.bundle"),
            Some(String::from("gone.part")),
            Some(IoErrorKind::NotFound)
        )]
    );
    assert!(doc.view().prim("/R").is_some());
    assert_eq!(value(&doc, "R"), None);

    // A format that builds its layer without the file still depends on
    // it: once it exists, a reload reads the layer again.
    let mut files = Files::with(&[("maybe.bundle", "prim M 1\noptional extra.part\n")]);
    files.absent.insert("extra.part".into());
    let mut doc = open(files, "maybe.bundle").unwrap();
    let root = doc.root_layer_id();
    assert_eq!(
        dependencies(&doc, root),
        ["extra.part <- extra.part @ source (io.not_found)"]
    );
    assert!(doc.external_asset_dependencies(root)[0].is_missing());
    assert!(
        doc.reload(ReloadPolicy::PreserveDirty)
            .unwrap()
            .layers
            .is_empty()
    );
    doc.storage_mut().supply("extra.part", "prim E 2\n");
    let prepared = doc.prepare_reload(ReloadPolicy::PreserveDirty).unwrap();
    assert_eq!(prepared.reloaded_layers(), [root]);
    assert_eq!(prepared.external_asset_dependencies(root)[0].error, None);
    prepared.commit();
    assert_eq!(value(&doc, "E"), Some(2));
    assert_eq!(
        dependencies(&doc, root),
        ["extra.part <- extra.part @ source"]
    );
}

#[test]
fn failed_attempts_are_dependencies_too() {
    // A read that fails is recorded, and reads the layer again once it
    // reads.
    let mut files = Files::with(&[("maybe.bundle", "prim M 1\noptional flaky.part\n")]);
    files.failing.insert("flaky.part".into());
    let mut doc = open(files, "maybe.bundle").unwrap();
    let root = doc.root_layer_id();
    assert_eq!(
        dependencies(&doc, root),
        ["flaky.part <- flaky.part @ source (io.storage)"]
    );
    assert!(
        doc.reload(ReloadPolicy::PreserveDirty)
            .unwrap()
            .layers
            .is_empty()
    );
    doc.storage_mut().supply("flaky.part", "prim F 3\n");
    assert_eq!(
        doc.reload(ReloadPolicy::PreserveDirty).unwrap().layers,
        [root]
    );
    assert_eq!(value(&doc, "F"), Some(3));
    // A path storage cannot resolve yet waits like an asset it cannot
    // read yet, whatever the format makes of it.
    let mut files = Files::with(&[("maybe.bundle", "prim M 1\noptional remote.part\n")]);
    files.unresolved.insert("remote.part".into());
    let mut doc = open(files, "maybe.bundle").unwrap();
    let root = doc.root_layer_id();
    assert_eq!(value(&doc, "M"), None);
    assert_eq!(
        wanted(&doc),
        [(
            String::from("remote.part"),
            String::from("remote.part"),
            AssetUse::Dependency,
            root
        )]
    );
    doc.storage_mut().unresolved.clear();
    doc.storage_mut().supply("remote.part", "prim R 4\n");
    doc.load_requested_assets().unwrap();
    assert_eq!(value(&doc, "R"), Some(4));
}

#[test]
fn a_path_that_resolves_elsewhere_reloads_its_layer() {
    // `defs.part` is found in a search directory, as is `lib/defs.part`,
    // the same file; then a `defs.part` appears beside the bundle.
    let mut files = Files::with(&[
        (
            "looks/a.bundle",
            "include defs.part\ninclude ../lib/defs.part\n",
        ),
        ("lib/defs.part", "prim D 1\n"),
    ]);
    files.search.push("lib".into());
    let mut doc = open(files, "looks/a.bundle").unwrap();
    let root = doc.root_layer_id();
    assert_eq!(
        dependencies(&doc, root),
        [
            "lib/defs.part <- defs.part @ source",
            "lib/defs.part <- ../lib/defs.part @ source",
        ]
    );
    assert!(
        doc.reload(ReloadPolicy::PreserveDirty)
            .unwrap()
            .layers
            .is_empty()
    );
    doc.storage_mut()
        .supply("looks/defs.part", "prim D 2\nprim E 3\n");
    assert_eq!(
        doc.reload(ReloadPolicy::PreserveDirty).unwrap().layers,
        [root]
    );
    assert_eq!(value(&doc, "E"), Some(3));
    assert_eq!(
        dependencies(&doc, root)[0],
        "looks/defs.part <- defs.part @ source"
    );
}

#[test]
fn a_changed_include_reloads_its_layer() {
    for versions in [false, true] {
        let mut files = Files::with(NESTED);
        files.versions = versions;
        files.supply(
            "root.usda",
            "#usda 1.0\n(\n    subLayers = [@looks/scene.bundle@]\n)\ndef \"Plain\" {}\n",
        );
        let mut doc = open(files, "root.usda").unwrap();
        let bundle = doc
            .load_report()
            .layers
            .iter()
            .copied()
            .find(|&id| doc.identifier(id) == Some("looks/scene.bundle"))
            .unwrap();
        // Nothing changed: nothing is published, and with versions nothing
        // is read.
        doc.storage().reads.clear();
        let report = doc.reload(ReloadPolicy::PreserveDirty).unwrap();
        assert!(report.layers.is_empty());
        if versions {
            assert!(doc.storage().reads.is_empty(), "{:?}", doc.storage().reads);
        }
        // A nested include changes: the layer is read again, the source
        // unchanged, and only it.
        doc.storage_mut()
            .supply("shared/c.part", "prim C 40\nprim D 5\n");
        let prepared = doc.prepare_reload(ReloadPolicy::PreserveDirty).unwrap();
        assert_eq!(prepared.reloaded_layers(), [bundle], "versions {versions}");
        prepared.commit();
        assert_eq!(value(&doc, "C"), Some(40));
        assert_eq!(value(&doc, "D"), Some(5));
        // A selected reload checks the layer's dependencies too.
        doc.storage_mut()
            .supply("looks/parts/a.part", "prim A 20\n");
        let report = doc
            .reload_layers(&[bundle], ReloadPolicy::PreserveDirty)
            .unwrap();
        assert_eq!(report.layers, [bundle]);
        assert_eq!(value(&doc, "A"), Some(20));
        // `a.part` no longer includes `b.part`: its record replaces the
        // last read's.
        assert_eq!(
            dependencies(&doc, bundle),
            [
                "looks/parts/a.part <- parts/a.part @ source",
                "looks/parts/b.part <- parts/b.part @ source",
                "shared/c.part <- ../../shared/c.part @ looks/parts/b.part",
            ]
        );
        // One that goes away fails the read again: the layer keeps what it
        // had, and the failure names the file.
        doc.storage_mut().remove("looks/parts/b.part");
        let report = doc.reload(ReloadPolicy::PreserveDirty).unwrap();
        assert_eq!(report.asset_failures.len(), 1);
        let failure = &report.asset_failures[0];
        assert_eq!(failure.error.kind, IoErrorKind::NotFound);
        assert_eq!(
            failure.error.identifier.as_deref(),
            Some("looks/parts/b.part")
        );
        assert_eq!(value(&doc, "B"), Some(3));
        assert_eq!(dependencies(&doc, bundle).len(), 3);
    }
}

#[test]
fn includes_not_supplied_yet_are_asked_for_together_and_read_again() {
    for threads in [1, 4] {
        let files = Files::with(&[
            (
                "root.usda",
                "#usda 1.0\n(\n    subLayers = [@looks/scene.bundle@]\n)\n",
            ),
            ("looks/scene.bundle", NESTED[0].1),
        ]);
        let mut doc = StageDocument::open(files, "root.usda", options(threads)).unwrap();
        let root = doc.root_layer_id();
        // The layer waits for both its includes at once, under their
        // identifiers and the sublayer's asset path.
        let sublayer = |identifier: &str| {
            (
                String::from(identifier),
                String::from("looks/scene.bundle"),
                AssetUse::Sublayer,
                root,
            )
        };
        assert_eq!(
            wanted(&doc),
            [
                sublayer("looks/parts/a.part"),
                sublayer("looks/parts/b.part")
            ]
        );
        assert_eq!(value(&doc, "Own"), None);
        // Each round supplies what the last asked for.
        let mut rounds = 0;
        loop {
            let asked = wanted(&doc);
            if asked.is_empty() {
                break;
            }
            for (identifier, _, _, _) in asked {
                let text = NESTED
                    .iter()
                    .find(|(name, _)| *name == identifier)
                    .unwrap()
                    .1;
                doc.storage_mut().supply(&identifier, text);
            }
            rounds += 1;
            doc.load_requested_assets().unwrap();
        }
        assert_eq!(rounds, 2);
        assert!(doc.asset_status().is_complete());
        for (prim, expected) in [("Own", 1), ("A", 2), ("B", 3), ("C", 4)] {
            assert_eq!(value(&doc, prim), Some(expected), "{prim}");
        }
    }
}

#[test]
fn a_root_waiting_on_includes_opens_empty_until_they_arrive() {
    for threads in [1, 4] {
        let files = Files::with(&[(
            "maybe.bundle",
            "prim M 1\noptional later.part\ninclude also.part\n",
        )]);
        let mut doc = StageDocument::open(files, "maybe.bundle", options(threads)).unwrap();
        let root = doc.root_layer_id();
        // Empty, and read-only so that saving cannot replace its source
        // with nothing; a format that leaves out a file it cannot read gets
        // no say in one that is not supplied yet.
        assert_eq!(value(&doc, "M"), None);
        assert_eq!(
            doc.store().layer_read_only(root),
            Some(ReadOnlyReason::AwaitingAssets)
        );
        let dependency = |identifier: &str| {
            (
                String::from(identifier),
                String::from(identifier),
                AssetUse::Dependency,
                root,
            )
        };
        assert_eq!(
            wanted(&doc),
            [dependency("later.part"), dependency("also.part")]
        );
        // Reading what was supplied does not compose, nor read the root
        // again, but no longer asks for it.
        doc.storage_mut().supply("later.part", "prim L 2\n");
        doc.storage_mut().supply("also.part", "prim A 3\n");
        doc.read_requested_assets().unwrap();
        assert!(wanted(&doc).is_empty());
        assert_eq!(value(&doc, "M"), None);
        let report = doc.load_requested_assets().unwrap();
        assert_eq!(report.layers, [root]);
        assert_eq!(value(&doc, "L"), Some(2));
        assert_eq!(value(&doc, "A"), Some(3));
        assert_eq!(doc.store().layer_read_only(root), None);
        assert!(!doc.is_dirty(root));
    }
}

#[test]
fn a_reload_waiting_on_an_include_keeps_the_layer_and_asks_for_it() {
    let mut files = Files::with(NESTED);
    files.releases = true;
    files.supply(
        "root.usda",
        "#usda 1.0\n(\n    subLayers = [@looks/scene.bundle@]\n)\n",
    );
    let mut doc = open(files, "root.usda").unwrap();
    let bundle = doc
        .load_report()
        .layers
        .iter()
        .copied()
        .find(|&id| doc.identifier(id) == Some("looks/scene.bundle"))
        .unwrap();
    // The bundle's source and the files it read stay: a change to one of
    // them reads it again. The USDA root's source is released.
    let held: Vec<&String> = doc.storage().files.keys().collect();
    assert_eq!(
        held,
        [
            "looks/parts/a.part",
            "looks/parts/b.part",
            "looks/scene.bundle",
            "shared/c.part"
        ]
    );
    // An include now includes a file not supplied yet: the layer keeps
    // its content, the failure names the file, and the document asks for
    // it.
    doc.storage_mut()
        .supply("looks/parts/a.part", "prim A 20\ninclude new.part\n");
    let report = doc.reload(ReloadPolicy::PreserveDirty).unwrap();
    assert!(report.layers.is_empty());
    let failure = &report.asset_failures[0];
    assert_eq!(failure.error.kind, IoErrorKind::Unavailable);
    assert_eq!(
        failure.error.identifier.as_deref(),
        Some("looks/parts/new.part")
    );
    assert_eq!(value(&doc, "A"), Some(2));
    assert_eq!(
        wanted(&doc),
        [(
            String::from("looks/parts/new.part"),
            String::from("new.part"),
            AssetUse::Dependency,
            bundle
        )]
    );
    doc.storage_mut()
        .supply("looks/parts/new.part", "prim N 6\n");
    let report = doc.load_requested_assets().unwrap();
    assert_eq!(report.layers, [bundle]);
    assert!(wanted(&doc).is_empty());
    assert_eq!(value(&doc, "A"), Some(20));
    assert_eq!(value(&doc, "N"), Some(6));
}

#[test]
fn a_source_one_layer_reads_stays_for_another_that_includes_it() {
    for threads in [1, 4] {
        let mut files = Files::with(&[
            (
                "root.usda",
                "#usda 1.0\n(\n    subLayers = [@a.bundle@, @z.bundle@]\n)\n",
            ),
            ("a.bundle", "prim A 1\n"),
            ("z.bundle", "prim Z 2\ninclude a.bundle\n"),
        ]);
        files.releases = true;
        let doc = StageDocument::open(files, "root.usda", options(threads)).unwrap();
        assert!(doc.asset_status().is_complete(), "threads {threads}");
        assert_eq!(value(&doc, "Z"), Some(2));
        let held: Vec<&String> = doc.storage().files.keys().collect();
        assert_eq!(held, ["a.bundle", "z.bundle"]);
    }
}

#[test]
fn releasing_a_layer_forgets_its_dependencies() {
    let mut files = Files::with(NESTED);
    files.supply(
        "root.usda",
        "#usda 1.0\ndef \"R\" (payload = @looks/scene.bundle@</Own>) {}\n",
    );
    let mut doc = open(files, "root.usda").unwrap();
    let bundle = doc
        .load_report()
        .layers
        .iter()
        .copied()
        .find(|&id| doc.identifier(id) == Some("looks/scene.bundle"))
        .unwrap();
    assert_eq!(dependencies(&doc, bundle).len(), 4);
    let prim = doc.store_mut().path("/R");
    let (store, live) = doc.parts_mut();
    live.unload(store, prim);
    doc.synchronize();
    let released = doc.release_unused_layers(&[]);
    assert_eq!(released.released.len(), 1);
    assert!(doc.external_asset_dependencies(bundle).is_empty());
}
