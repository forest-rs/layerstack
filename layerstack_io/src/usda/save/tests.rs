// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

use alloc::string::ToString;
use alloc::sync::Arc;
use alloc::vec;

use layerstack::doc::{LayerId, Reference, SublayerEntry};
use layerstack::path::PropertyPath;
use layerstack::property::PropertySpec;
use layerstack::spline::{CurveType, Extrapolation, KnotInterp, SplineDataType};
use layerstack::{AssetResolveError, AssetResolver, ResolvedAsset};

use super::*;

/// Resolves every asset to a fresh, empty layer, so arcs survive import.
struct AnyAsset(u64);

impl AssetResolver for AnyAsset {
    fn resolve(
        &mut self,
        asset_path: &str,
        _: Option<LayerId>,
        _: &TokenInterner,
        _: &PathInterner,
    ) -> Result<ResolvedAsset, AssetResolveError> {
        self.0 += 1;
        Ok(ResolvedAsset {
            layer_id: LayerId(self.0),
            resolved_path: Arc::from(format!("/resolved/{asset_path}").as_str()),
            layer: None,
        })
    }

    fn resolved_path(&self, _: LayerId) -> Option<&str> {
        None
    }
}

struct Imported {
    layer: Layer,
    tokens: TokenInterner,
    paths: PathInterner,
}

impl Imported {
    fn new(source: &str) -> Self {
        let parsed = crate::usda::parser::parse(source);
        assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
        let tokens = TokenInterner::default();
        let paths = PathInterner::default();
        let result = crate::usda::emit::emit(
            &parsed.layer,
            LayerId(1),
            &tokens,
            &paths,
            &mut AnyAsset(100),
        );
        assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
        Self {
            layer: result.layer,
            tokens,
            paths,
        }
    }

    fn property(&mut self, path: &str) -> &mut PropertySpec {
        let path = PropertyPath::parse(path, &self.tokens, &self.paths).unwrap();
        self.layer.property_mut(path).unwrap()
    }

    /// Saves the layer as one string, checking that streaming it writes
    /// the same text.
    fn save(&self) -> Result<String, LayerSaveError> {
        let text = save_usda(&self.layer, &self.tokens, &self.paths);
        let document = usda_document(&self.layer, &self.tokens, &self.paths)
            .and_then(|doc| doc.to_usda().map_err(LayerSaveError::Document));
        assert_eq!(text, document, "document writer");
        let mut streamed = Pieces::default();
        let result = save_usda_to(&self.layer, &self.tokens, &self.paths, &mut streamed);
        match &text {
            Ok(text) => {
                result.unwrap();
                assert_eq!(&streamed.text, text, "streamed text");
            }
            Err(error) => {
                assert_eq!(result.as_ref(), Err(error), "streamed error");
                assert!(streamed.text.is_empty(), "nothing streamed before an error");
            }
        }
        text
    }
}

#[test]
fn applied_schemas_preserve_list_edits_and_diagnostics() {
    let mut input = Imported::new(
        r#"#usda 1.0
def "A" (
    delete apiSchemas = ["OldAPI"]
    prepend apiSchemas = ["CollectionAPI:set"]
    append apiSchemas = ["NewAPI"]
)
{
    string label = "example"
    def "B" (
        apiSchemas = None
    ) {}
}
"#,
    );
    input.save().unwrap();

    let a = input
        .paths
        .intern(Path::parse_absolute("/A", &input.tokens).unwrap());
    let key = input.tokens.intern("apiSchemas");
    input
        .layer
        .prim_mut(a)
        .unwrap()
        .set_field(key, ListOp::<TokenId>::new());
    assert_eq!(
        input.save(),
        Err(LayerSaveError::Document(WriteError::InvalidListOp {
            path: "/A#apiSchemas".into(),
        }))
    );

    let mut op = ListOp::explicit(vec![input.tokens.intern("SomeAPI")]);
    op.prepend.push(input.tokens.intern("AnotherAPI"));
    input.layer.prim_mut(a).unwrap().set_field(key, op);
    assert_eq!(
        input.save(),
        Err(LayerSaveError::Invalid {
            path: "/A#apiSchemas".into(),
            problem: Invalid::MixedListOp,
        })
    );
}

#[test]
fn comparison_retains_exact_property_groups_and_lowers_other_groups() {
    let Imported {
        layer,
        tokens,
        paths,
    } = Imported::new(
        r#"#usda 1.0
def Scope "A" (prepend apiSchemas = ["ExampleAPI"])
{
    reorder properties = ["same", "unlisted"]
    uniform string same = "value"
    rel link = </A.same>
    def "same" {}
}
def "B"
{
    int exact = 1
    float weight.timeSamples = { 1: 2 }
}
"#,
    );
    let original = usdc_document(&layer, &tokens, &paths).unwrap();
    let mut prepared = prepare_comparison(layer, &tokens, &paths).unwrap();
    assert_eq!(prepared.properties.len(), 1);
    assert_eq!(prepared.document.prims[1].properties.len(), 2);
    assert!(prepared.document.prims[0].properties.is_empty());
    prepared.document.prims[0].properties = prepared.properties["/A"]
        .iter()
        .map(|entry| canonical_property(entry, "/A", &tokens, &paths).unwrap())
        .collect();
    assert_eq!(prepared.document, original);
}

#[test]
fn comparison_keeps_variant_only_properties_in_the_document() {
    let Imported {
        layer,
        tokens,
        paths,
    } = Imported::new(
        r#"#usda 1.0
def "A" (prepend variantSets = "mode")
{
    variantSet "mode" = {
        "on" {
            def "B" { int a = 1; }
        }
    }
}
"#,
    );
    let original = usdc_document(&layer, &tokens, &paths).unwrap();
    let prepared = prepare_comparison(layer, &tokens, &paths).unwrap();
    assert!(prepared.properties.is_empty());
    assert_eq!(prepared.document, original);
}

#[test]
fn comparison_preserves_duplicate_property_and_pseudo_root_errors() {
    for prim_path in ["/A", "/"] {
        let Imported {
            mut layer,
            tokens,
            paths,
        } = Imported::new("#usda 1.0\ndef \"A\" { int a = 1; int b = 2; }\n");
        let owner = paths.intern(Path::parse_absolute(prim_path, &tokens).unwrap());
        let source = paths.intern(Path::parse_absolute("/A", &tokens).unwrap());
        let property = layer.prim(source).unwrap().properties[0].clone();
        layer.prim_mut(owner).unwrap().properties.push(property);
        let expected = usdc_document(&layer, &tokens, &paths).unwrap_err();
        if prim_path == "/" {
            assert!(matches!(
                expected,
                LayerSaveError::Invalid {
                    problem: Invalid::PseudoRootOpinions,
                    ..
                }
            ));
        } else {
            assert!(matches!(
                expected,
                LayerSaveError::Document(WriteError::Duplicate { .. })
            ));
        }
        assert_eq!(
            prepare_comparison(layer, &tokens, &paths).unwrap_err(),
            expected
        );
    }
}

#[test]
fn comparison_preserves_lowering_error_precedence() {
    let declarations =
        "#usda 1.0\ndef \"A\" { string bad = \"a\0b\"; }\ndef \"B\" { int exact = 1; }\n";
    for extra in ["", "def \"C\" (customData = { asset[] bad = [] }) {}\n"] {
        let Imported {
            layer,
            tokens,
            paths,
        } = Imported::new(&format!("{declarations}{extra}"));
        let expected = usdc_document(&layer, &tokens, &paths).unwrap_err();
        if extra.is_empty() {
            assert!(
                matches!(expected, LayerSaveError::Document(WriteError::NulInString { ref path }) if path == "/A.bad")
            );
        } else {
            assert!(
                matches!(expected, LayerSaveError::Unsupported { ref path, .. } if path == "/C#customData/bad")
            );
        }
        assert_eq!(
            prepare_comparison(layer, &tokens, &paths).unwrap_err(),
            expected
        );
    }
}

/// A sink recording the pieces it is handed.
#[derive(Default)]
struct Pieces {
    text: String,
    pieces: usize,
    largest: usize,
}

impl fmt::Write for Pieces {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        self.text.push_str(s);
        self.pieces += 1;
        self.largest = self.largest.max(s.len());
        Ok(())
    }
}

/// A sink refusing every piece after its first `accepts`.
struct Refusing {
    accepts: usize,
    calls: usize,
}

impl fmt::Write for Refusing {
    fn write_str(&mut self, _: &str) -> fmt::Result {
        self.calls += 1;
        if self.calls > self.accepts {
            Err(fmt::Error)
        } else {
            Ok(())
        }
    }
}

/// A layer whose text is several streaming pieces long: many prims, and
/// one array longer than a piece.
fn large_source() -> String {
    let mut source = String::from("#usda 1.0\n\ndef \"Root\"\n{\n    float[] samples = [");
    for i in 0..30_000 {
        if i > 0 {
            source.push_str(", ");
        }
        source.push_str(&format!("{}.25", i % 977));
    }
    source.push_str("]\n");
    for i in 0..2_000 {
        source.push_str(&format!(
            "    def Xform \"Child{i}\"\n    {{\n        double3 xformOp:translate = ({i}, 0.5, -1)\n        uniform token[] xformOpOrder = [\"xformOp:translate\"]\n    }}\n"
        ));
    }
    source.push_str("}\n");
    source
}

#[test]
fn streams_the_text_save_usda_returns_in_pieces() {
    let imported = Imported::new(&large_source());
    let text = save_usda(&imported.layer, &imported.tokens, &imported.paths).unwrap();
    assert!(text.len() > 4 * 64 * 1024, "{} bytes", text.len());
    let mut streamed = Pieces::default();
    save_usda_to(
        &imported.layer,
        &imported.tokens,
        &imported.paths,
        &mut streamed,
    )
    .unwrap();
    assert!(streamed.pieces > 4, "{} pieces", streamed.pieces);
    assert_eq!(streamed.text, text);
}

#[test]
fn prepared_text_can_replay_large_utf8_values_in_bounded_pieces() {
    let mut layer = Imported::new(
        r#"#usda 1.0
def "World" {
    string message = ""
    rel links = [</World.message>, </World/É>]
    int item10 = 10
    int item2 = 2
    def "É" (active = false) {}
}
"#,
    );
    let value = ["猫é".repeat(80_000), "\t\n\"".into(), "℘".repeat(70_000)].concat();
    layer.property("/World.message").default = Some(LayerValue::string(value));
    let expected = layer.save().unwrap();
    let prepared = prepare_usda(&layer.layer, &layer.tokens, &layer.paths).unwrap();
    for _ in 0..2 {
        let mut sink = Pieces::default();
        prepared.write_to(&mut sink).unwrap();
        assert_eq!(sink.text, expected);
        assert!(sink.largest <= 64 * 1024 + 4096, "{}", sink.largest);
    }
}

#[test]
fn a_refusing_sink_stops_the_save_with_a_sink_error() {
    let imported = Imported::new(&large_source());
    for accepts in [0, 1, 3] {
        let mut sink = Refusing { accepts, calls: 0 };
        assert_eq!(
            save_usda_to(
                &imported.layer,
                &imported.tokens,
                &imported.paths,
                &mut sink
            ),
            Err(LayerSaveError::Sink)
        );
        assert_eq!(sink.calls, accepts + 1, "nothing more after the refusal");
    }
}

const SOURCE: &str = r#"#usda 1.0
(
    "Authored for the save tests."
    defaultPrim = "Asset"
    doc = """Layer docs."""
    metersPerUnit = 0.01
    customLayerData = {
        string source = "./textures/a.png"
    }
)

reorder rootPrims = ["Asset", "Other"]

def Xform "Asset" (
    prepend apiSchemas = ["MaterialBindingAPI", "CollectionAPI:lod"]
    kind = "component"
    instanceable = false
    customData = {
        dictionary profilesInfo = {
            string[] "vnd.example" = ["usd.geom.mesh"]
        }
    }
)
{
    reorder nameChildren = ["Low", "High"]
    reorder properties = ["b", "a"]
    rel material:binding = </Asset/Looks/M>
    custom uniform token exedra:mode = "fast" (
        allowedTokens = ["fast", "slow"]
    )
    float a = 1 (
        limits = {
            dictionary soft = {
                float min = 0
                float max = 5
            }
        }
    )
    float b.connect = </Asset.a>
    asset tex = @./textures/a.png@
    string note = "/Asset/Looks/M"
    prepend rel exedra:targets = [</Asset/High>, </Asset.a>]
    int[] ids = [1, 2, 3]
    point3f[] points = []
    double c = None

    def Scope "High"
    {
    }

    def Scope "Low"
    {
    }
}

over "Other"
{
}
"#;

#[test]
fn saves_an_edited_layer_as_authored() {
    let mut imported = Imported::new(SOURCE);
    // One source edit through the layer API.
    imported.property("/Asset.a").default = Some(LayerValue::Float(2.5));

    let text = imported.save().unwrap();
    let expected = r#"#usda 1.0
(
    "Authored for the save tests."
    customLayerData = {
        string source = "./textures/a.png"
    }
    defaultPrim = "Asset"
    doc = "Layer docs."
    metersPerUnit = 0.01
)

reorder rootPrims = ["Asset", "Other"]

def Xform "Asset" (
    prepend apiSchemas = ["MaterialBindingAPI", "CollectionAPI:lod"]
    customData = {
        dictionary profilesInfo = {
            string[] "vnd.example" = ["usd.geom.mesh"]
        }
    }
    instanceable = false
    kind = "component"
)
{
    reorder properties = ["b", "a"]
    reorder nameChildren = ["Low", "High"]
    float a = 2.5 (
        limits = {
            dictionary soft = {
                float max = 5
                float min = 0
            }
        }
    )
    float b.connect = </Asset.a>
    double c = None
    custom uniform token exedra:mode = "fast" (
        allowedTokens = ["fast", "slow"]
    )
    prepend rel exedra:targets = [
        </Asset/High>,
        </Asset.a>,
    ]
    int[] ids = [1, 2, 3]
    rel material:binding = </Asset/Looks/M>
    string note = "/Asset/Looks/M"
    point3f[] points = []
    asset tex = @./textures/a.png@

    def Scope "High"
    {
    }

    def Scope "Low"
    {
    }
}

over "Other"
{
}

"#;
    assert_eq!(text, expected, "saved text");

    // Saving the reimported file changes nothing.
    assert_eq!(Imported::new(&text).save().unwrap(), text, "stable");
}

/// Native `token[]` and `string[]` arrays, empty ones included, save as
/// the arrays they hold.
///
/// Spec: AOUSD Core §6.2 (text value types and their arrays).
#[test]
fn saves_native_text_arrays() {
    let source = "#usda 1.0\ndef \"A\"\n{\n    token[] t = []\n    string[] s = []\n    token[] e = []\n    string[] f = []\n}\n";
    let mut imported = Imported::new(source);
    let names = vec![imported.tokens.intern("x"), imported.tokens.intern("y z")];
    imported.property("/A.t").default = Some(LayerValue::from(names));
    let texts: layerstack::StringArray = ["", "a \"b\"", "c"].into_iter().collect();
    imported.property("/A.s").default = Some(LayerValue::from(texts));
    imported.property("/A.e").default = Some(LayerValue::from(Vec::<TokenId>::new()));
    imported.property("/A.f").default = Some(LayerValue::from(layerstack::StringArray::new()));
    let text = imported.save().unwrap();
    let expected = r#"#usda 1.0

def "A"
{
    token[] e = []
    string[] f = []
    string[] s = ["", 'a "b"', "c"]
    token[] t = ["x", "y z"]
}

"#;
    assert_eq!(text, expected, "saved text");
    assert_eq!(Imported::new(&text).save().unwrap(), text, "stable");

    // A dictionary's empty text arrays keep the type they are read with.
    let source = "#usda 1.0\n\ndef \"A\" (\n    customData = {\n        string[] e = []\n        token[] f = []\n        string[] g = [\"x\"]\n    }\n)\n{\n}\n\n";
    assert_eq!(Imported::new(source).save().unwrap(), source);
}

/// Each unsupported feature is reported with its source path, and nothing
/// is written.
#[test]
fn rejects_unsupported_features_with_their_source_paths() {
    let cases: &[(&str, &str, Unsupported)] = &[(
        "#usda 1.0\ndef \"A\" (\n    customData = {\n        asset[] e = []\n    }\n)\n{\n}\n",
        "/A#customData/e",
        Unsupported::Value("untyped empty array"),
    )];
    for (source, path, feature) in cases {
        assert_eq!(
            Imported::new(source).save(),
            Err(LayerSaveError::Unsupported {
                path: path.to_string(),
                feature: *feature,
            }),
            "{source}"
        );
    }
}

/// A mixed list op, which the USDA importer does not produce, built
/// through the layer API.
#[test]
fn rejects_unsupported_slots_built_through_the_api() {
    let source = "#usda 1.0\ndef \"A\"\n{\n    float a = 1\n    rel r = </A>\n}\n";

    let mut imported = Imported::new(source);
    let targets = imported.property("/A.r").targets.as_mut().unwrap();
    targets.prepend = targets.explicit.clone().unwrap();
    assert_eq!(
        imported.save(),
        Err(LayerSaveError::Invalid {
            path: "/A.r".into(),
            problem: Invalid::MixedListOp
        }),
        "explicit list and edits"
    );
}

/// Arcs are written by their authored asset paths; an arc into another
/// layer built from its layer id alone has none to write.
#[test]
fn arcs_need_authored_asset_paths() {
    let source = "#usda 1.0\ndef \"A\"\n{\n}\n";
    let mut imported = Imported::new(source);
    imported
        .layer
        .sublayers_mut()
        .push(SublayerEntry::new(LayerId(9)));
    assert_eq!(
        imported.save(),
        Err(LayerSaveError::Invalid {
            path: "/".into(),
            problem: Invalid::ArcWithoutAsset
        }),
        "a sublayer by layer id"
    );
    *imported.layer.sublayers_mut() = vec![SublayerEntry::with_asset(
        LayerId(9),
        "./base.usda",
        layerstack::LayerOffset {
            offset: 1.5,
            scale: 1.0,
        },
    )];
    let prim = Path::parse_absolute("/A", &imported.tokens).unwrap();
    let prim = imported.paths.intern(prim);
    let spec = imported.layer.prim_mut(prim).unwrap();
    spec.add_reference(Reference::with_asset(LayerId(9), prim, "./x.usda"));
    // An internal reference: into the layer itself, without an asset path.
    spec.add_reference(Reference::to_default_prim(LayerId(1)));
    let text = imported.save().unwrap();
    assert!(
        text.contains("    subLayers = [\n        @./base.usda@ (offset = 1.5)\n    ]\n"),
        "{text}"
    );
    assert!(
        text.contains("    append references = [\n        @./x.usda@</A>,\n        <>\n    ]\n"),
        "{text}"
    );

    let spec = imported.layer.prim_mut(prim).unwrap();
    spec.add_reference(Reference::new(LayerId(9), prim));
    assert_eq!(
        imported.save(),
        Err(LayerSaveError::Invalid {
            path: "/A".into(),
            problem: Invalid::ArcWithoutAsset
        }),
        "a reference by layer id"
    );
}

/// An arc list that repeats an item within one operation is rejected before
/// any output, for every arc family: OpenUSD refuses to open such a layer.
/// The same item in a `delete` and a `prepend` is kept, as OpenUSD keeps
/// it.
///
/// Spec: AOUSD Core §6.6.3 (list operations).
#[test]
fn rejects_repeated_arcs_within_one_operation() {
    let source = "#usda 1.0\ndef \"A\"\n{\n}\n\nclass \"C\"\n{\n}\n";
    let mut imported = Imported::new(source);
    let a = Path::parse_absolute("/A", &imported.tokens).unwrap();
    let a = imported.paths.intern(a);
    let c = Path::parse_absolute("/C", &imported.tokens).unwrap();
    let c = imported.paths.intern(c);
    let arc = Reference::with_asset(LayerId(9), c, "./r.usda");
    /// Repeats an item in one of the prim's arc lists.
    type Repeat = fn(&mut PrimSpec, PathId, &Reference);
    let cases: [(&str, Repeat); 4] = [
        ("inherits", |spec, c, _| {
            spec.rare_mut().inherits.make_mut().explicit = Some(vec![c, c]);
        }),
        ("specializes", |spec, c, _| {
            spec.rare_mut().specializes.make_mut().prepend = vec![c, c];
        }),
        ("references", |spec, _, arc| {
            spec.references.make_mut().append = vec![arc.clone(), arc.clone()];
        }),
        ("payload", |spec, _, arc| {
            spec.payloads.make_mut().delete = vec![arc.clone(), arc.clone()];
        }),
    ];
    for (key, edit) in cases {
        let mut layer = imported.layer.clone();
        edit(layer.prim_mut(a).unwrap(), c, &arc);
        assert_eq!(
            save_usda(&layer, &imported.tokens, &imported.paths),
            Err(LayerSaveError::Document(WriteError::InvalidListOp {
                path: format!("/A#{key}")
            })),
            "{key}"
        );
    }

    let spec = imported.layer.prim_mut(a).unwrap();
    spec.rare_mut().inherits.make_mut().delete = vec![c];
    spec.rare_mut().inherits.make_mut().prepend = vec![c];
    let text = imported.save().unwrap();
    assert!(
        text.contains("    delete inherits = </C>\n    prepend inherits = </C>\n"),
        "{text}"
    );
}

/// Every arc form is written as authored: list-op forms and explicit empty
/// lists, external and internal references and payloads, prim paths or
/// the `defaultPrim`, layer offsets and scales, and inherit and specialize
/// paths (relative ones as the absolute paths they name).
///
/// Spec: AOUSD Core §10.3.1 (sublayers), §10.3.2.1–§10.3.2.4 (references,
/// payloads, inherits, specializes), §16.2.17.5 (arc syntax).
#[test]
fn saves_composition_arcs_as_authored() {
    let source = r#"#usda 1.0
(
    defaultPrim = "A"
    subLayers = [
        @./strong.usda@ (offset = -2.5; scale = 0.5),
        @./weak.usdc@
    ]
)

def "A" (
    kind = "group"
    delete inherits = </C>
    append inherits = <../D>
    payload = [@./p.usda@</P> (scale = 2), </A/B>]
    prepend references = [@./r.usda@ (offset = 3), <>]
    append references = @./r.usda@</R>
    specializes = None
)
{
    def "B" (
        references = None
        payload = @./q.usda@
        inherits = </C>
    )
    {
    }
}

class "C"
{
}

class "D"
{
}
"#;
    let text = Imported::new(source).save().unwrap();
    let expected = r#"#usda 1.0
(
    defaultPrim = "A"
    subLayers = [
        @./strong.usda@ (offset = -2.5; scale = 0.5),
        @./weak.usdc@
    ]
)

def "A" (
    delete inherits = </C>
    append inherits = </D>
    kind = "group"
    payload = [
        @./p.usda@</P> (scale = 2),
        </A/B>
    ]
    prepend references = [
        @./r.usda@ (offset = 3),
        <>
    ]
    append references = @./r.usda@</R>
    specializes = None
)
{
    def "B" (
        inherits = </C>
        payload = @./q.usda@
        references = None
    )
    {
    }
}

class "C"
{
}

class "D"
{
}

"#;
    assert_eq!(text, expected, "saved text");
    assert_eq!(Imported::new(&text).save().unwrap(), text, "stable");
}

/// Resolves no asset, as when an imported layer's dependencies are absent.
struct NoAsset;

impl AssetResolver for NoAsset {
    fn resolve(
        &mut self,
        _: &str,
        _: Option<LayerId>,
        _: &TokenInterner,
        _: &PathInterner,
    ) -> Result<ResolvedAsset, AssetResolveError> {
        Err(AssetResolveError::NotFound)
    }

    fn resolved_path(&self, _: LayerId) -> Option<&str> {
        None
    }
}

/// A reference, payload or sublayer whose asset did not resolve on import
/// is kept as an unresolved arc (`Reference::unresolved`,
/// `SublayerEntry::unresolved`), and saved as authored like any other; it
/// is not taken as absent.
#[test]
fn saves_unresolved_arcs_as_authored() {
    for source in [
        "#usda 1.0\ndef \"A\"\n{\n    def \"B\" (\n        references = @./absent.usda@</Model> (offset = 4)\n    )\n    {\n    }\n}\n",
        "#usda 1.0\ndef \"A\" (\n    prepend payload = @./absent.usdc@\n)\n{\n}\n",
        "#usda 1.0\n(\n    subLayers = [\n        @./absent.usda@ (scale = 3)\n    ]\n)\n\ndef \"A\"\n{\n}\n",
    ] {
        let parsed = crate::usda::parser::parse(source);
        assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
        let tokens = TokenInterner::default();
        let paths = PathInterner::default();
        let result =
            crate::usda::emit::emit(&parsed.layer, LayerId(1), &tokens, &paths, &mut NoAsset);
        let arcs = result
            .layer
            .prims()
            .values()
            .flat_map(|p| {
                p.references
                    .explicit
                    .iter()
                    .flatten()
                    .chain(&p.payloads.prepend)
            })
            .filter(|arc| arc.is_unresolved())
            .count()
            + result
                .layer
                .sublayers()
                .iter()
                .filter(|s| s.is_unresolved())
                .count();
        assert_eq!(arcs, 1, "the importer keeps the unresolved arc");
        let saved = save_usda(&result.layer, &tokens, &paths).unwrap();
        assert_eq!(saved, Imported::new(source).save().unwrap(), "{source}");
        assert!(saved.contains("@./absent."), "{saved}");
    }
}

/// A layer the formats cannot hold as it stands.
#[test]
fn rejects_invalid_layers() {
    let source = "#usda 1.0\ndef \"A\"\n{\n    float a = 1\n}\n";

    let mut imported = Imported::new(source);
    let b = Path::parse_absolute("/A/B", &imported.tokens).unwrap();
    let b = imported.paths.intern(b);
    imported.layer.insert_prim(b, PrimSpec::def());
    assert_eq!(
        imported.save(),
        Err(LayerSaveError::Invalid {
            path: "/A/B".into(),
            problem: Invalid::UnlistedPrim
        }),
        "a prim no parent lists"
    );

    let mut imported = Imported::new(source);
    let a = Path::parse_absolute("/A", &imported.tokens).unwrap();
    let a = imported.paths.intern(a);
    let name = imported.tokens.intern("Missing");
    let spec = imported.layer.prim_mut(a).unwrap();
    spec.authored_children.push(name);
    assert_eq!(
        imported.save(),
        Err(LayerSaveError::Invalid {
            path: "/A/Missing".into(),
            problem: Invalid::MissingChildSpec
        }),
        "a listed child without a spec"
    );

    // A spec with no specifier, as `Sdf.CreatePrimInLayer` makes one, is
    // written with OpenUSD's fallback, `over`.
    let mut imported = Imported::new(source);
    imported.layer.prim_mut(a).unwrap().specifier = None;
    let saved = imported.save().expect("no specifier saves");
    assert!(saved.contains("over \"A\""), "no specifier: {saved}");

    let mut imported = Imported::new("#usda 1.0\ndef \"A\"\n{\n    rel r\n}\n");
    imported.property("/A.r").time_samples = vec![(0.0, LayerValue::Bool(true))].into();
    assert_eq!(
        imported.save(),
        Err(LayerSaveError::Invalid {
            path: "/A.r".into(),
            problem: Invalid::RelationshipValue
        }),
        "a relationship with time samples"
    );

    let mut imported = Imported::new(source);
    imported.property("/A.a").type_name = None;
    assert_eq!(
        imported.save(),
        Err(LayerSaveError::Invalid {
            path: "/A.a".into(),
            problem: Invalid::MissingTypeName
        }),
        "untyped attribute"
    );

    // The writers' validation still applies to what the layer authors.
    let mut imported = Imported::new(source);
    let key = imported.tokens.intern("hidden");
    imported
        .layer
        .prim_mut(a)
        .unwrap()
        .set_field(key, LayerValue::Blocked);
    assert_eq!(
        imported.save(),
        Err(LayerSaveError::Document(WriteError::MisplacedBlock {
            path: "/A#hidden".into()
        })),
        "a blocked metadata field"
    );
}

/// Time samples are written as authored: next to a default or alone, with
/// blocked samples, typed empty arrays and an empty sample map; a sample
/// time the formats cannot order is rejected before any output.
///
/// Spec: AOUSD Core §16.2.16.3 (time samples), §12.3.6 (blocked samples).
/// Metadata no schema registers, authored as list-op statements, reads
/// and saves on the layer as on a prim: OpenUSD writes it so on either
/// (`Sdf_FileIOUtility::WriteListOp`), and reads it back.
///
/// Spec: AOUSD Core §7.4 (metadata), §16.2.14 (list-op statements).
#[test]
fn saves_list_op_metadata_on_the_layer() {
    let source = r#"#usda 1.0
(
    delete ids = [3]
    append ids = [1, 2]
    prepend tags = ["a", "b"]
)

def "A" (
    prepend tags = ["c"]
)
{
}

"#;
    let text = Imported::new(source).save().unwrap();
    assert_eq!(text, source);
}

#[test]
fn saves_time_samples() {
    let source = r#"#usda 1.0
def "A"
{
    double x = 1
    double x.timeSamples = {
        0: 1,
        1.5: None,
        2: -0.25,
    }
    int[] ids.timeSamples = {
        0: [1, 2],
        1: [],
    }
    uniform timecode cue.timeSamples = {
        3: 4.5,
    }
    float quiet.timeSamples = {
    }
    custom token mode.timeSamples = {
        0: "idle",
    }
}
"#;
    let mut imported = Imported::new(source);
    let text = imported.save().unwrap();
    let expected = r#"#usda 1.0

def "A"
{
    uniform timecode cue.timeSamples = {
        3: 4.5,
    }
    int[] ids.timeSamples = {
        0: [1, 2],
        1: [],
    }
    custom token mode
    token mode.timeSamples = {
        0: "idle",
    }
    float quiet.timeSamples = {
    }
    double x = 1
    double x.timeSamples = {
        0: 1,
        1.5: None,
        2: -0.25,
    }
}

"#;
    assert_eq!(text, expected, "saved text");
    assert_eq!(Imported::new(&text).save().unwrap(), text, "stable");

    imported.property("/A.x").time_samples = vec![
        (1.0, LayerValue::Double(1.0)),
        (0.0, LayerValue::Double(2.0)),
    ]
    .into();
    assert_eq!(
        imported.save(),
        Err(LayerSaveError::Document(WriteError::InvalidTimeSamples {
            path: "/A.x".into()
        })),
        "unordered sample times"
    );
    imported.property("/A.x").time_samples = vec![(0.0, LayerValue::Float(1.0))].into();
    assert_eq!(
        imported.save(),
        Err(LayerSaveError::Document(WriteError::TypeMismatch {
            path: "/A.x".into(),
            type_name: "double".into()
        })),
        "a sample of another type"
    );
}

/// List-op metadata of every element type and the value types beyond the
/// common ones are written as authored; a path list op, which USDA
/// metadata cannot spell, is still rejected.
///
/// Spec: AOUSD Core §6.2–§6.3 (value types), §6.6.3 (list operations),
/// §16.2.14 (list-op syntax).
#[test]
fn saves_list_op_metadata_and_every_value_type() {
    let source = r#"#usda 1.0

def "A" (
    prepend clipSets = ["motion"]
    delete inactiveIds = [3, 7]
)
{
    uchar c = 200
    uchar[] cs = [0, 255]
    quatd d = (0.5, 0.5, 0.5, 0.5)
    quatf[] fs = []
    half h = 0.1
    half[] hs = [0, 0.5, 1]
    matrix2d m = ( (1, 0.5), (0, 1) )
    matrix4d[] ms = [( (1, 0, 0, 0), (0, 1, 0, 0), (0, 0, 1, 0), (2, 3, 4, 1) )]
    matrix3d n = ( (1, 0, 0), (0, 1, 0), (0, 0, 1) )
    quatf q = (1, 0, 0.5, 0)
    quath[] qs = [(1, 0, 0, 0)]
    half3 t = (1, 0.5, -0)
    color3h[] ts = [(0.25, 0.5, 1)]
    uint64 u = 18446744073709551615
    uint64[] us = [1, 2]
}
"#;
    let text = Imported::new(source).save().unwrap();
    // A half is written in six significant digits, as OpenUSD writes it,
    // which read back as the same half. Properties are in OpenUSD's
    // order, and OpenUSD ends a layer with a blank line.
    let expected = source.replace("half h = 0.1", "half h = 0.0999756") + "\n";
    assert_eq!(text, expected, "saved text");
    assert_eq!(Imported::new(&text).save().unwrap(), text, "stable");

    let mut imported = Imported::new(source);
    let a = Path::parse_absolute("/A", &imported.tokens).unwrap();
    let a = imported.paths.intern(a);
    let key = imported.tokens.intern("exedraTargets");
    let target = TargetPath::parse("/A", &imported.tokens, &imported.paths).unwrap();
    imported.layer.prim_mut(a).unwrap().set_field(
        key,
        FieldValue::PathListOp(Box::new(ListOp::explicit(vec![target]))),
    );
    assert_eq!(
        imported.save(),
        Err(LayerSaveError::Unsupported {
            path: "/A#exedraTargets".into(),
            feature: Unsupported::ListOpMetadata("path list op")
        }),
        "a path list op"
    );
}

/// Splines save as OpenUSD writes them and read back as the same splines.
#[test]
fn saves_splines() {
    let source = r#"#usda 1.0

def "A"
{
    double height.spline = {
        bezier,
        pre: linear,
        post: sloped(0.57),
        loop: (15, 25, 0, 2, 11.7),
        7: 5.5 & 7.21; pre (0, 0); post held,
        15: 8.18; post curve (2.49, 1.17),
        20: 14.72; pre (3.77, -1.4); post curve (1.1, -1.4),
        30: 1; pre (0.5, 0); post none,
    }
    float sway.spline = {
        hermite,
        pre: loop repeat,
        post: none,
        0: 0.1; pre (0); post curve (0.25),
        10: 1; pre (-0.5); post linear,
    }
    half twist = 1
    half twist.spline = {
        0: 0.5; pre (0, 0); post held,
    }
}

"#;
    let imported = Imported::new(source);
    let text = imported.save().unwrap();
    assert_eq!(text, source, "saved text");
    assert_eq!(
        Imported::new(&text).layer,
        imported.layer,
        "reads back the same"
    );

    let a = Path::parse_absolute("/A", &Imported::new(source).tokens).unwrap();
    let imported = Imported::new(source);
    let a = imported.paths.intern(a);
    let height = imported.tokens.intern("height");
    let spline = imported.layer.prims()[&a]
        .property(height)
        .unwrap()
        .spline
        .clone()
        .unwrap();
    assert_eq!(spline.data_type, SplineDataType::Double);
    assert_eq!(spline.default_curve_type, CurveType::Bezier);
    assert_eq!(spline.pre_extrapolation, Extrapolation::Linear);
    assert_eq!(spline.post_extrapolation, Extrapolation::Sloped(0.57));
    let knot = &spline.knots[0];
    assert_eq!(
        (knot.time, knot.pre_value, knot.value),
        (7.0, Some(5.5), 7.21)
    );
    assert_eq!(knot.next_interp, KnotInterp::Held);
    let knot = &spline.knots[2];
    assert_eq!(
        (
            knot.pre_tan_width,
            knot.pre_tan_slope,
            knot.post_tan_width,
            knot.post_tan_slope
        ),
        (3.77, -1.4, 1.1, -1.4)
    );
    // Knot custom data follows the normal typed dictionary grammar.
    let parsed = crate::usda::parser::parse(
        "#usda 1.0\ndef \"A\"\n{\n    double a.spline = {\n        1: 0; { string n = \"x\" },\n    }\n}\n",
    );
    assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
    let crate::usda::ast::PrimChild::Attribute(attribute) = &parsed.layer.prims[0].children[0]
    else {
        panic!("attribute")
    };
    assert_eq!(attribute.spline_custom_data[0].0, 1.);
    assert_eq!(attribute.spline_custom_data[0].1[0].key, "n");
}

/// Half and float spline knots hold values of their type, as OpenUSD's
/// parser stores them: `1.0004` is the half `1`.
#[test]
fn spline_knots_are_quantized_to_their_type() {
    let source = "#usda 1.0\ndef \"A\"\n{\n    half h.spline = {\n        0: 1.0004; post held,\n    }\n    float f.spline = {\n        0: 0.1 & 0.3; post held,\n    }\n}\n";
    let mut imported = Imported::new(source);
    let knot = |imported: &mut Imported, path: &str| {
        imported.property(path).spline.clone().unwrap().knots[0].clone()
    };
    let half = knot(&mut imported, "/A.h");
    assert_eq!(half.value, 1.0);
    assert_eq!(
        imported
            .property("/A.h")
            .spline
            .as_ref()
            .unwrap()
            .evaluate(0.0),
        Some(1.0)
    );
    let float = knot(&mut imported, "/A.f");
    assert_eq!(
        (float.pre_value, float.value),
        (Some(f64::from(0.1_f32)), f64::from(0.3_f32))
    );
}

/// A spline knot's own curve type has no USDA form: saving one that
/// differs from the spline's is an error, never a silent rewrite.
#[test]
fn a_knot_curve_type_is_not_rewritten() {
    let source = "#usda 1.0\ndef \"A\"\n{\n    double d.spline = {\n        bezier,\n        0: 0; pre (0, 0); post curve (1, 1),\n        1: 1; pre (1, 1); post held,\n    }\n}\n";
    let mut imported = Imported::new(source);
    let spline = imported.property("/A.d").spline.as_mut().unwrap();
    let before = spline.evaluate(0.5);
    spline.knots[0].curve_type = CurveType::Hermite;
    assert_eq!(
        imported
            .property("/A.d")
            .spline
            .as_ref()
            .unwrap()
            .evaluate(0.5),
        before,
        "evaluation follows the spline's curve type"
    );
    assert_eq!(
        imported.save(),
        Err(LayerSaveError::Document(WriteError::KnotCurveType {
            path: "/A.d".into()
        }))
    );
}

/// The rejection reaches splines in nested variant sets and in the prims
/// they hold.
#[test]
fn a_knot_curve_type_in_a_nested_variant_is_not_rewritten() {
    use crate::usda::writer::{Attribute, Document, Prim, Property, VariantSet, WriteError};
    use layerstack::spline::{Knot, SplineData};

    let knot = |time: f64, curve_type| Knot {
        custom_data: Vec::new(),
        pre_tan_algorithm: layerstack::spline::TangentAlgorithm::None,
        post_tan_algorithm: layerstack::spline::TangentAlgorithm::None,

        time,
        value: time,
        pre_value: None,
        next_interp: KnotInterp::Curve,
        curve_type,
        pre_tan_maya_form: false,
        post_tan_maya_form: false,
        pre_tan_width: 0.0,
        post_tan_width: 0.0,
        pre_tan_slope: 0.0,
        post_tan_slope: 0.0,
    };
    let spline = SplineData {
        pre_loop_boundary: None,
        post_loop_boundary: None,

        data_type: SplineDataType::Double,
        default_curve_type: CurveType::Bezier,
        pre_extrapolation: Extrapolation::Held,
        post_extrapolation: Extrapolation::Held,
        loop_params: None,
        knots: vec![knot(0.0, CurveType::Hermite), knot(1.0, CurveType::Bezier)],
    };
    let attribute = Property::Attribute(Attribute {
        spline: Some(Box::new(spline)),
        ..Attribute::declared("d", "double")
    });
    let variant = |name: &str| Prim::new(Specifier::Over, None, name);
    let set = |name: &str, variant: Prim| VariantSet {
        name: name.into(),
        variants: vec![variant],
    };

    // `/A{outer=x}{inner=y}.d`
    let mut inner = variant("y");
    inner.properties.push(attribute.clone());
    let mut outer = variant("x");
    outer.variant_sets.push(set("inner", inner));
    let mut a = Prim::def("Xform", "A");
    a.variant_sets.push(set("outer", outer));
    let doc = Document {
        prims: vec![a],
        ..Document::new()
    };
    assert_eq!(
        doc.to_usda(),
        Err(WriteError::KnotCurveType {
            path: "/A{outer=x}{inner=y}.d".into()
        })
    );

    // `/A{outer=x}{inner=y}Child.d`
    let mut child = Prim::def("Xform", "Child");
    child.properties.push(attribute);
    let mut inner = variant("y");
    inner.children.push(child);
    let mut outer = variant("x");
    outer.variant_sets.push(set("inner", inner));
    let mut a = Prim::def("Xform", "A");
    a.variant_sets.push(set("outer", outer));
    let doc = Document {
        prims: vec![a],
        ..Document::new()
    };
    assert_eq!(
        doc.to_usda(),
        Err(WriteError::KnotCurveType {
            path: "/A{outer=x}{inner=y}Child.d".into()
        })
    );
}

/// `permission`, `hasOwnedSubLayers` and `timecode` metadata values save
/// as authored and read back the same.
#[test]
fn saves_permissions_and_timecode_metadata() {
    let source = r#"#usda 1.0
(
    hasOwnedSubLayers = true
)

def "A" (
    customData = {
        timecode cue = 12
        dictionary season = {
            timecode[] frost = [1, 9.5]
        }
    }
    permission = private
)
{
    rel r (
        permission = private
    )
    double x = 1 (
        permission = public
    )
}

"#;
    let text = Imported::new(source).save().unwrap();
    assert_eq!(text, source, "saved text");
    assert_eq!(Imported::new(&text).layer, Imported::new(source).layer);
}

/// `duration` and `duration[]` values (OpenUSD 26.11 `GfDuration`) save
/// as authored, with the `#usda 1.4` header OpenUSD writes for them
/// (`_StringFromVtValueHelper`, `pxr/usd/sdf/fileIO_Common.cpp`), and
/// read back the same. The text is the one usd-core 26.11 writes for this
/// layer.
#[test]
fn saves_durations_with_usda_1_4() {
    let source = r#"#usda 1.4

def "P" (
    customData = {
        duration dur = 4
        dictionary nested = {
            duration[] spans = [1, 0.0999756]
        }
    }
)
{
    custom duration d = 2.5
    duration d.timeSamples = {
        3: -1,
    }
    custom duration[] ds = [1, 0.125, 1e+300, -0, inf]
    custom duration small = 24
}

"#;
    let imported = Imported::new(&source.replace("#usda 1.4", "#usda 1.0"));
    let text = imported.save().unwrap();
    assert_eq!(text, source, "saved text");
    assert_eq!(Imported::new(&text).layer, imported.layer);
}

/// A property spec added through the API, a relationship between
/// attributes, lands where it was authored.
#[test]
fn keeps_interleaved_property_order() {
    let mut imported = Imported::new("#usda 1.0\ndef \"A\"\n{\n    int x = 1\n    int z = 2\n}\n");
    let a = Path::parse_absolute("/A", &imported.tokens).unwrap();
    let a = imported.paths.intern(a);
    let y = imported.tokens.intern("y");
    let target = TargetPath::parse("/A.x", &imported.tokens, &imported.paths).unwrap();
    let spec = imported.layer.prim_mut(a).unwrap();
    spec.properties.insert(
        1,
        PropertyEntry {
            name: y,
            spec: PropertySpec::relationship()
                .with_targets(ListOp::explicit(vec![target]))
                .into(),
        },
    );
    let text = imported.save().unwrap();
    assert!(
        text.contains("    int x = 1\n    rel y = </A.x>\n    int z = 2\n"),
        "{text}"
    );
}

const VARIANTS: &str = r#"#usda 1.0
(
    defaultPrim = "Forest"
)

def Xform "Forest" (
    variants = {
        string density = "dense"
    }
    prepend variantSets = "density"
)
{
    def Xform "Tree" (
        variants = {
            string season = "summer"
        }
        prepend variantSets = ["season", "shape"]
    )
    {
        double height = 1
        variantSet "season" = {
            "summer" (
                prepend references = </Library/Leaves>
                variants = {
                    string size = "tall"
                }
                prepend variantSets = "size"
            ) {
                double height = 4
                float sway.timeSamples = {
                    0: 0,
                    24: 1,
                }

                def Mesh "Canopy"
                {
                    color3f[] primvars:displayColor = [(0.1, 0.5, 0.1)]
                }
                variantSet "size" = {
                    "short" {
                        double height = 3

                    }
                    "tall" {
                        double height = 9

                        def Scope "Crown"
                        {
                        }

                    }
                }

            }
            "winter" (
                kind = "component"
            ) {
                double height = 2

            }
        }
    }
    variantSet "density" = {
        "dense" {
            over "Tree" (
                variants = {
                    string season = "winter"
                }
            )
            {
            }

            def "Rock" (
                variants = {
                    string moss = "covered"
                }
                prepend variantSets = "moss"
            )
            {
                int count = 3
                variantSet "moss" = {
                    "bare" {

                    }
                    "covered" {
                        def Scope "Moss"
                        {
                        }

                    }
                }
            }

        }
        "sparse" {

        }
    }
}

class "Library"
{
    def "Leaves"
    {
        token shade = "green"
    }
}
"#;

/// Variant sets and selections are saved with every branch: metadata,
/// arcs, properties with time samples, child prims (a prim spec kept
/// apart from the one outside the branch included) and nested sets;
/// saving the saved layer changes nothing.
///
/// Spec: AOUSD Core §7.3.6, §7.6.6–§7.6.7, §10.3.2.5.
#[test]
fn saves_variant_sets_and_selections() {
    let imported = Imported::new(VARIANTS);
    let text = imported.save().unwrap();
    // The source is OpenUSD's export of itself, but for the blank line
    // that ends a layer.
    assert_eq!(text, String::from(VARIANTS) + "\n");
    assert_eq!(Imported::new(&text).save().unwrap(), text, "stable");
}

/// Prim specs in a branch that the branch does not list or that are
/// missing are rejected with their variant-qualified paths.
#[test]
fn rejects_misplaced_variant_specs() {
    let source = "#usda 1.0\ndef \"A\"\n{\n    variantSet \"v\" = {\n        \"x\" {\n            def \"B\"\n            {\n            }\n        }\n    }\n}\n";
    fn branch(imported: &mut Imported) -> &mut VariantSpec {
        let a = Path::parse_absolute("/A", &imported.tokens).unwrap();
        let a = imported.paths.intern(a);
        let v = imported.tokens.intern("v");
        let x = imported.tokens.intern("x");
        imported
            .layer
            .prim_mut(a)
            .unwrap()
            .rare_mut()
            .variant_sets
            .get_mut(&v)
            .unwrap()
            .variants
            .get_mut(&x)
            .unwrap()
    }
    let invalid = |path: &str, problem| {
        Err(LayerSaveError::Invalid {
            path: path.into(),
            problem,
        })
    };

    let mut imported = Imported::new(source);
    branch(&mut imported).authored_children.clear();
    assert_eq!(
        imported.save(),
        invalid("/A{v=x}B", Invalid::UnlistedPrim),
        "a branch prim spec the branch does not list"
    );

    let mut imported = Imported::new(source);
    let c = imported.tokens.intern("C");
    branch(&mut imported).authored_children.push(c);
    assert_eq!(
        imported.save(),
        invalid("/A{v=x}C", Invalid::MissingChildSpec),
        "a branch child without a prim spec"
    );
}

/// A lowered document shares the layer's numeric array buffers.
#[test]
fn lowering_shares_numeric_array_buffers() {
    let mut imported =
        Imported::new("#usda 1.0\ndef \"A\"\n{\n    float3[] points = [(0, 1, 2), (3, 4, 5)]\n}\n");
    let Some(LayerValue::TypedArray(layerstack::TypedArray::Vec3f(points))) =
        imported.property("/A.points").default.clone()
    else {
        panic!("a native float3[] array");
    };
    let document = usda_document(&imported.layer, &imported.tokens, &imported.paths).unwrap();
    let Property::Attribute(attribute) = &document.prims[0].properties[0] else {
        panic!("points attribute");
    };
    let Some(Value::Float3Array(lowered)) = &attribute.value else {
        panic!("a float3[] value");
    };
    assert_eq!(lowered.as_ptr(), points.as_ptr());
}

/// `IoText` streams into an `io::Write` and keeps the error that stopped
/// it.
#[cfg(feature = "std")]
#[test]
fn io_text_streams_into_io_writers_and_keeps_their_error() {
    use crate::usda::writer::IoText;

    /// Takes `room` bytes, then fails.
    struct Full {
        room: usize,
    }
    impl std::io::Write for Full {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            if bytes.len() > self.room {
                return Err(std::io::Error::other("device full"));
            }
            self.room -= bytes.len();
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    let imported = Imported::new(&large_source());
    let text = save_usda(&imported.layer, &imported.tokens, &imported.paths).unwrap();
    let mut bytes = IoText::new(Vec::new());
    save_usda_to(
        &imported.layer,
        &imported.tokens,
        &imported.paths,
        &mut bytes,
    )
    .unwrap();
    assert!(bytes.take_error().is_none());
    assert_eq!(bytes.into_inner(), text.as_bytes());

    let mut full = IoText::new(Full { room: 100_000 });
    assert_eq!(
        save_usda_to(
            &imported.layer,
            &imported.tokens,
            &imported.paths,
            &mut full
        ),
        Err(LayerSaveError::Sink)
    );
    assert_eq!(full.take_error().unwrap().to_string(), "device full");
}

/// A layer value converts to the writer value saving it writes: tokens as
/// text, each value with its own type, dictionaries entry by entry.
#[test]
fn layer_values_convert_to_writer_values() {
    let tokens = TokenInterner::default();
    let leaf = tokens.intern("leaf");
    let convert = |value: &LayerValue| Value::from_layer_value(value, &tokens);
    assert_eq!(
        convert(&LayerValue::Token(leaf)),
        Ok(Value::Token("leaf".into()))
    );
    assert_eq!(
        convert(&LayerValue::TimeCode(24.0)),
        Ok(Value::TimeCode(24.0))
    );
    assert_eq!(
        convert(&LayerValue::Array(vec![LayerValue::Vec3f([1.0, 2.0, 3.0])])),
        Ok(Value::Float3Array(vec![[1.0, 2.0, 3.0]].into()))
    );
    let typed = LayerValue::TypedArray(layerstack::TypedArray::from(vec![leaf, leaf]));
    assert_eq!(
        convert(&typed),
        Ok(Value::TokenArray(vec!["leaf".into(), "leaf".into()]))
    );
    let entries = vec![(
        Arc::from("kind"),
        FieldValue::Value(LayerValue::Token(leaf)),
    )];
    assert_eq!(
        convert(&LayerValue::Dictionary(entries)),
        Ok(Value::Dictionary(vec![(
            "kind".into(),
            Value::Token("leaf".into())
        )]))
    );
    assert!(matches!(
        convert(&LayerValue::Null),
        Err(LayerSaveError::Unsupported { .. })
    ));
}
