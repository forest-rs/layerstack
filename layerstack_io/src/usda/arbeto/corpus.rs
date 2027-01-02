// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Differential checks against the lossless reader and direct import.

use super::parse;
use crate::usda::{self, parser};
use layerstack::{LayerId, NoAssets, PathInterner, TokenInterner};
use std::{fs, process::Command, string::String};

fn compare(path: &str, text: &str) -> bool {
    let reference = parser::parse_cst(text);
    let result = parse(text);
    assert_eq!(
        result.is_ok(),
        reference.diagnostics.is_empty(),
        "{path} generated {:?}, reference {:?}",
        result.as_ref().err(),
        reference.diagnostics
    );
    let tokens = TokenInterner::default();
    let paths = PathInterner::default();
    let direct = super::read(text, LayerId(1), &tokens, &paths, &mut NoAssets);
    let syntax = match result {
        Ok(syntax) => syntax,
        Err(error) => {
            assert_eq!(direct.unwrap_err(), error, "{path}");
            return false;
        }
    };
    assert_eq!(
        syntax
            .root()
            .leaves()
            .map(|leaf| leaf.text())
            .collect::<String>(),
        text,
        "{path}"
    );
    let direct = direct.unwrap();
    assert!(
        super::bridge::reduce(text).is_some(),
        "{path} unexpectedly retried the whole file"
    );
    let actual = syntax.read(LayerId(1), &tokens, &paths, &mut NoAssets);
    assert_eq!(actual.is_rejected(), direct.is_rejected(), "{path}");
    assert!(
        actual.diagnostics().eq(direct.diagnostics()),
        "{path} direct {:?} vs lossless {:?}",
        direct.diagnostics().collect::<std::vec::Vec<_>>(),
        actual.diagnostics().collect::<std::vec::Vec<_>>()
    );
    assert_eq!(
        usda::save_usda(&actual.emitted.layer, &tokens, &paths),
        usda::save_usda(&direct.emitted.layer, &tokens, &paths),
        "{path}"
    );
    let expected = usda::read_usda(text, LayerId(1), &tokens, &paths, &mut NoAssets);
    assert_eq!(actual.is_rejected(), expected.is_rejected(), "{path}");
    // The streaming reader sometimes includes trailing trivia in a statement.
    // The start byte, severity and message must agree.
    let mut left = actual.diagnostics();
    let mut right = expected.diagnostics();
    loop {
        match (left.next(), right.next()) {
            (None, None) => break,
            (Some(a), Some(b)) => {
                assert_eq!(
                    (a.span.start, a.severity, &a.message),
                    (b.span.start, b.severity, &b.message),
                    "{path}"
                );
                assert!(
                    usda::lexer::Lexer::new(
                        &text[a.span.end.min(b.span.end) as usize
                            ..a.span.end.max(b.span.end) as usize]
                    )
                    .all(|token| usda::cst::SyntaxKind::from(token.kind).is_trivia()),
                    "{path} {a} {b}"
                );
            }
            (a, b) => panic!("{path} {a:?} {b:?}"),
        }
    }
    assert_eq!(
        usda::save_usda(&actual.emitted.layer, &tokens, &paths),
        usda::save_usda(&expected.emitted.layer, &tokens, &paths),
        "{path}"
    );
    true
}

#[test]
#[ignore = "requires a Layerstack git checkout with the complete fixture corpus"]
fn checked_in_layers() {
    let paths = Command::new("git")
        .args(["ls-files", "-z", "../*.usda"])
        .output()
        .unwrap();
    assert!(paths.status.success(), "git ls-files failed");
    let mut counts = [0; 2];
    for path in core::str::from_utf8(&paths.stdout)
        .unwrap()
        .split_terminator('\0')
    {
        let text = fs::read_to_string(path).unwrap();
        counts[usize::from(compare(path, &text))] += 1;
    }
    assert!(
        counts[0] > 0 && counts[1] > 0,
        "expected positive and negative fixtures"
    );
    std::println!("{} accepted, {} syntax errors", counts[1], counts[0]);
}

#[test]
fn string_runs_stop_at_escapes_and_whole_delimiters() {
    assert!(compare(
        "strings",
        r#"#usda 1.0
def "Text" {
    string a = "one \"two\" three"
    string b = 'four \'five\' six'
    string c = """single " and double "" quotes
and a second line"""
    string d = '''single ' and double '' quotes
with UTF-8 λ'''
}
"#
    ));
}

#[test]
fn typed_fields() {
    assert!(
        compare(
            "fields",
            r#"#usda 1.0
(
    defaultPrim = "Ice"
    subLayers = [@base.usda@ (offset = 3; scale = 2)]
)
def Xform "Ice" (
    kind = "component"
    variants = { string look = "blue" }
    prepend variantSets = "look"
    prepend references = @scene.usda@</Root>
    prefixSubstitutions = {"/a": "/b", "/x": "/y"}
) {
    custom float user:size = 1 (doc = "radius")
    float user:size.timeSamples = { 1: 4, 2: None }
    float output . /* comment */ connect = </Ice.user:size>
    rel target = </Ice>
    variantSet "look" = {
        "blue" {
            color3f[] colors = [(0, .5, 1)]
        }
    }
}
"#
        ),
        "layer must parse"
    );
}

#[test]
fn attribute_suffixes_start_at_the_dot_after_comments() {
    let text = r#"#usda 1.0
def "World" {
    float bare /* no suffix */
    float size /* scale */ .timeSamples = {1: 2}
    float output /* link */ .connect = </World.size>
    double x /* curve */ .spline = {bezier, 0: 3}
    float value /* default */ = 2 /* docs */ (doc = "size")
    float label /* docs */ (doc = "label")
}
"#;
    assert!(compare("attribute tails", text));
    let syntax = parse(text).unwrap();
    for suffix in ["samples", "connection", "spline"] {
        let node = syntax.root().walk().find(|n| n.is_rule(suffix)).unwrap();
        assert!(node.text().starts_with('.'));
    }
    let bare = syntax
        .root()
        .walk()
        .find(|n| n.is_rule("attribute"))
        .unwrap();
    assert_eq!(bare.text(), "float bare");
}

#[test]
fn edits_splines_and_composition() {
    assert!(
        compare(
            "animation",
            r#"#usda 1.0
(
    relocates = { </Old>: </New> }
)
class "Base" {}
def "New" (
    inherits = </Base>
    specializes = [</Default>]
    payload = @@@foo@bar.usda@@@</Root> (offset = -2)
    customData = { dictionary inner = { string label = 'été' } }
) {
    int[] indices = edit [resize 4 fill 2; write 5 to [-1]; insert 3 at [0]]
    double x.spline = {
        bezier,
        pre: linear,
        post: sloped(0.5),
        0: 3 & 4; post held,
        2: 8; pre (1, 0); post curve (1, 0),
    }
    string note = """line
# not a comment }"""
    reorder properties = ["note", "indices"]
}
over "Later" {}
reorder rootPrims = ["New", "Later"]
"#
        ),
        "animation must parse"
    );
}

#[test]
fn direct_attributes_keep_scalar_semantics_and_complex_neighbors() {
    let text = r#"#usda 1.0
def "World" {
    int64 low = -9223372036854775808
    uint64 high = 18446744073709551615
    double user:zero = -0
    double fine = -.5e-2
    double bottom = -inf
    bool enabled = True
    string title = "ice\ncrystal"
    token bare
    asset user:source = @@@a\@@@b.usda@@@
    float fallback = None
    float target /* link */ .connect = </World.user:zero>
    custom uniform float explicit = 1 (doc = "label")
    int[] packed = [1, 2]
    float3 tuple = (1, 2, 3)
    float samples.timeSamples = {1: 2}
    float another = 3
}
"#;
    assert!(compare("mixed attributes", text));
    let read = |text| {
        super::read(
            text,
            LayerId(1),
            &TokenInterner::default(),
            &PathInterner::default(),
            &mut NoAssets,
        )
        .unwrap()
    };
    // The plain statement never opens a private lowering node.
    let empty = read("#usda 1.0\ndef \"A\" {}");
    let scalar = read("#usda 1.0\ndef \"A\" { float user:size = 1\n}");
    assert_eq!(empty.stats.syntax_nodes, 0);
    assert_eq!(scalar.stats.syntax_nodes, 0);
    assert!(!scalar.has_errors());

    let numeric = read(
        r#"#usda 1.0
def "A" {
    float3[] points = [(1, 2, 3), (4, 5, 6)]
    float3 position = (1, 2, 3)
    int[] ids = [9, 10]
}
"#,
    );
    assert!(!numeric.has_errors());
    assert_eq!(numeric.stats.syntax_nodes, 0);
    assert_eq!(numeric.stats.numeric_arrays, 2);
    assert_eq!(numeric.stats.numeric_elements, 4);
}

#[test]
fn typed_defaults_and_fallbacks_keep_their_field_and_diagnostic_order() {
    assert!(compare(
        "mixed numeric defaults",
        r#"#usda 1.0
def "World" {
    quatf orientation = (1, 2, 3, 4)
    int2 wide = (1, 2147483648)
    float[] weights = [0.5, 0.25]
    float3[] short = [(1, 2)]
    double[] blocked = None
    uchar[] indices = [256, 0]
    float3 offset = (1, 2, 3)
    int[] ids.timeSamples = {1: [9, 10], 2: None}
}
"#
    ));
}

#[test]
fn metadata_entries_release_their_lowering_nodes() {
    let peak = |n| {
        let text = std::format!("#usda 1.0\n(\n{})\n", "metersPerUnit = 1\n".repeat(n));
        super::read(
            &text,
            LayerId(1),
            &TokenInterner::default(),
            &PathInterner::default(),
            &mut NoAssets,
        )
        .unwrap()
        .stats
        .syntax_nodes
    };
    assert_eq!(peak(1), peak(256));
}

#[test]
fn projected_references_keep_their_source_spans_and_validation() {
    assert!(compare(
        "references",
        r#"#usda 1.0
def "World" {
    asset user:label = @@@a\@@@b.usda@@@
    rel user:link = </World.user:label>
}
"#
    ));
    let (tokens, paths) = (TokenInterner::default(), PathInterner::default());
    for (declaration, value) in [
        ("rel user:link", "</Bad Name>"),
        ("asset user:label", "@bad\tname@"),
    ] {
        let text = std::format!("#usda 1.0\ndef \"World\" {{ {declaration} = {value}\n}}");
        let syntax = parse(&text).unwrap();
        assert!(super::bridge::reduce(&text).is_some());
        let retained = syntax.read(LayerId(1), &tokens, &paths, &mut NoAssets);
        let direct = super::read(&text, LayerId(1), &tokens, &paths, &mut NoAssets).unwrap();
        assert!(direct.has_errors());
        assert_eq!(direct.diagnostics().next().unwrap().span.text(&text), value);
        assert!(direct.diagnostics().eq(retained.diagnostics()));
    }
}

#[test]
fn invalid_statements() {
    for statement in [
        "int x = 1 int y = 2",
        "double x =\n2",
        "string label = \"unterminated",
        "rel targets = [</A>, 7]",
        "delete float x = 1",
        "int a: = 2",
        "float[] a = edit [append 2 append 4]",
        "float a.timeSamples = { 1: }",
        "float x.connect = </Root.x> (doc = \"bad\")",
        "double x.unknown = 7",
        "kind x = 3",
        "float ² = 3",
        "float user:² = 3",
        "float x = (1, 2",
        "float[] x = [1 2]",
        "float[] x = [- 2]",
        "float[] x = [1e]",
        "float[] x = [1\n, 2]",
        "float2[] x = [(1 2)]",
        "float x = 1; ;",
    ] {
        let text = std::format!("#usda 1.0\ndef \"W\" {{\n{statement}\n}}");
        let error = parse(&text).unwrap_err();
        let direct = super::read(
            &text,
            LayerId(1),
            &TokenInterner::default(),
            &PathInterner::default(),
            &mut NoAssets,
        );
        assert_eq!(direct.unwrap_err(), error, "{statement}");
    }
}

#[test]
fn excessive_nesting_stops_at_the_opener() {
    let prefix = "#usda 1.0\ndef \"A\" {\nint[] x = ";
    let text = std::format!("{prefix}{}0{}\n}}", "[".repeat(1000), "]".repeat(1000));
    let error = parse(&text).unwrap_err();
    assert_eq!(error.span.text(&text), "[");
    assert_eq!(
        error.span.start as usize,
        prefix.len() + parser::MAX_VALUE_DEPTH - 1
    );
}

#[test]
fn numeric_arrays_keep_lossless_syntax_but_skip_per_element_lowering() {
    let text = std::format!(
        r#"#usda 1.0
def Mesh "M" {{
    point3f[] points = [{}] (customData = {{ int[] flags = [2, 3] }})
    point3f[] points.timeSamples = {{ 1: None, 2: [(1, 2, 3)], 3: [(4, 5, 6)] }}
}}
"#,
        "(1.25, -2.5, 3.75),".repeat(1024)
    );
    assert!(compare("points", &text), "numeric array layer must parse");
    let tokens = TokenInterner::default();
    let paths = PathInterner::default();
    let stats = super::bridge::reduce(&text)
        .expect("no lossless retry for dense fields")
        .emit(usda::emit::LayerImport::new(
            LayerId(1),
            &tokens,
            &paths,
            &mut NoAssets,
            None,
        ))
        .stats;
    assert_eq!(stats.numeric_elements, 1026);
    assert_eq!(stats.numeric_arrays, 3);
    assert!(stats.syntax_nodes < 150);
    let layer = parse(&text).unwrap();
    let read = layer.read(
        LayerId(1),
        &TokenInterner::default(),
        &PathInterner::default(),
        &mut NoAssets,
    );
    assert!(!read.has_errors(), "{:?}", read.diagnostics().next());
    assert_eq!(read.stats.numeric_arrays, 3);
    assert_eq!(read.stats.numeric_elements, 1026);
    assert_eq!(
        layer.root().walk().filter(|n| n.is_rule("tuple")).count(),
        1026
    );
    assert!(read.stats.syntax_nodes < 150, "{:?}", read.stats);
}

#[test]
fn declared_type_owns_array_marker_across_comments_and_dictionary_entries() {
    let text = r#"#usda 1.0
def "A" {
    float /* units */ [ ] samples = [1, 2]
    float level = 3 (customData = { int[] flags = [4, 5] })
    float[] weights.timeSamples = { 1: [6, 7] }
}
"#;
    assert!(compare("declared-type", text));
    let read = super::read(
        text,
        LayerId(1),
        &TokenInterner::default(),
        &PathInterner::default(),
        &mut NoAssets,
    )
    .unwrap();
    assert_eq!(read.stats.numeric_arrays, 2);
    assert_eq!(read.stats.numeric_elements, 4);
}

#[test]
fn malformed_or_generic_arrays_keep_conversion_diagnostics() {
    for declaration in [
        "point3f[] points = [(1, 2), (3, 4)]",
        "uchar[] values = [0, 300]",
        "double[] values = []",
        "string[] values = [\"ice\"]",
        "int[] values = [1, 2, 3] (customData = { float[] weights = [0.5] })",
    ] {
        let text = std::format!("#usda 1.0\ndef \"M\" {{\n    {declaration}\n}}");
        assert!(compare(declaration, &text), "array layer must parse");
    }
}

#[test]
fn components_retain_coordinates_and_trivia() {
    let text = r#"#usda 1.0
def /* prim */ "M" {
    float3 /* type */ offset = (1, /* y */ -2.5, 3)
    matrix2d axes = ((1, 0), (0, 1))
}
"#;
    assert!(compare("components", text));
    let syntax = parse(text).unwrap();
    let y = syntax
        .root()
        .walk()
        .find(|n| n.text() == "-2.5" && n.is_rule("number"))
        .unwrap();
    assert_eq!(y.span().start, text.find("-2.5").unwrap());
    assert_eq!(y.span().end, y.span().start + 4);

    let mixed = text.replace("(1, /* y */ -2.5, 3)", "(1, /* y */ (2, 3), 4)");
    let syntax = parse(&mixed).unwrap();
    assert_eq!(
        syntax.root().walk().filter(|n| n.is_rule("tuple")).count(),
        5
    );
    assert_eq!(
        syntax.root().leaves().map(|n| n.text()).collect::<String>(),
        mixed
    );

    let invalid = text.replace("(1, /* y */ -2.5, 3)", "(1, (2, ²), 3)");
    let err = parse(&invalid).unwrap_err();
    assert_eq!(err.span.text(&invalid), "²");
}

#[test]
fn numeric_candidates_obey_the_complete_grammar() {
    // Mutate both delimiters and numbers, including the boundaries where
    // the recovery lexer is more permissive than the grammar.
    for (ty, field) in [("float", "[-1.2e+3, .5,]"), ("float2", "[(1,2),(3,4)]")] {
        for i in 0..field.len() {
            for byte in b" \t\n.,()+-eE09" {
                let mut candidate = String::from(field);
                candidate.replace_range(i..=i, &String::from(char::from(*byte)));
                let text = std::format!("#usda 1.0\ndef \"A\" {{ {ty}[] a = {candidate}\n}}");
                assert_eq!(
                    super::bridge::reduce(&text).is_some(),
                    parse(&text).is_ok(),
                    "{ty}[] {candidate:?}"
                );
            }
        }
    }
}

#[test]
fn expand_only_the_mismatched_field_before_resolving_assets() {
    use layerstack::{AssetResolveError, AssetResolver, ResolvedAsset};

    struct Counter(std::vec::Vec<String>);
    impl AssetResolver for Counter {
        fn resolve(
            &mut self,
            path: &str,
            _: Option<LayerId>,
            _: &TokenInterner,
            _: &PathInterner,
        ) -> Result<ResolvedAsset, AssetResolveError> {
            self.0.push(String::from(path));
            Err(AssetResolveError::NotFound)
        }
        fn resolved_path(&self, _: LayerId) -> Option<&str> {
            None
        }
    }

    let text = r#"#usda 1.0
(
    subLayers = [@first.usda@, @second.usda@]
    defaultPrim = "A"
)
def "A" (references = @external.usda@) {
    float[] a = [1, 2, 3]
    float2[] b = [(1, 2, 3)]
    float[] c = [1, /* marker */ 2]
}
"#;
    assert!(super::bridge::reduce(text).is_some());

    let tokens = TokenInterner::default();
    let paths = PathInterner::default();
    let mut resolver = Counter(std::vec::Vec::new());
    let invalid = text.replace("(1, 2, 3)", "(1 2)");
    assert!(super::read(&invalid, LayerId(1), &tokens, &paths, &mut resolver).is_err());
    assert!(resolver.0.is_empty());
    let result = super::read(text, LayerId(1), &tokens, &paths, &mut resolver).unwrap();
    assert_eq!(result.stats.numeric_arrays, 2);
    assert_eq!(result.stats.numeric_elements, 5);
    assert_eq!(resolver.0, ["first.usda", "second.usda", "external.usda"]);
    assert!(result.has_errors());
}

#[test]
fn packed_coordinates_count_the_array_and_tuple_toward_nesting() {
    let limit = parser::MAX_VALUE_DEPTH;
    for depth in [limit - 2, limit - 1] {
        let text = std::format!(
            "#usda 1.0\n{}float2[] a = [(1, 2)]\n{}",
            "def \"P\" {\n".repeat(depth),
            "}\n".repeat(depth),
        );
        let fits = depth + 2 <= limit;
        assert_eq!(parse(&text).is_ok(), fits);
        assert_eq!(super::bridge::reduce(&text).is_some(), fits);
    }
}

#[test]
fn closed_statements_release_their_lowering_nodes() {
    fn read(count: usize) -> usize {
        use core::fmt::Write;
        let mut text = String::from("#usda 1.0\ndef Xform \"World\" {\n");
        for i in 0..count {
            writeln!(
                text,
                "def Mesh \"M{i}\" {{ float size = 1; int[] a = [1, 2]; }}"
            )
            .unwrap();
        }
        text.push_str("}\n");
        let result = super::read(
            &text,
            LayerId(1),
            &TokenInterner::default(),
            &PathInterner::default(),
            &mut NoAssets,
        )
        .unwrap();
        assert!(!result.has_errors(), "{:?}", result.diagnostics().next());
        assert_eq!(result.stats.numeric_arrays, count);
        result.stats.syntax_nodes
    }
    assert_eq!(read(1), read(256));
}

#[test]
fn variant_branches_keep_their_own_numeric_fields() {
    assert!(compare(
        "variants",
        r#"#usda 1.0
def "A" (prepend variantSets = "style") {
    int[] before = [1,2]
    variantSet "style" = {
        "left" {
            def "Nested" {
                float2[] a = [(1, 2), (3, 4)]
            }
        }
        "right" {
            int[] indices.timeSamples = {1: None, 2: [5, 6]}
        }
    }
    int[] after = [7]
}
"#
    ));
}

#[test]
fn a_candidate_cannot_hide_a_separator_or_nested_value() {
    for value in [
        "[1, \"a]b\"]",
        "[1, (2, 3)]",
        "[(1,2), ((3,4), 5)]",
        "[1, /* ] */ 2]",
        "[1, @a]b@]",
        "[1, (2, ²)]",
        "[1, 2e+]",
    ] {
        let text = std::format!("#usda 1.0\ndef \"A\" {{ float[] x = {value}\n}}");
        let (tokens, paths) = (TokenInterner::default(), PathInterner::default());
        let actual = super::read(&text, LayerId(1), &tokens, &paths, &mut NoAssets);
        match parse(&text) {
            Ok(syntax) => {
                let expected = syntax.read(LayerId(1), &tokens, &paths, &mut NoAssets);
                let actual = actual.unwrap();
                assert_eq!(actual.emitted.layer, expected.emitted.layer, "{value}");
                assert!(actual.diagnostics().eq(expected.diagnostics()), "{value}");
            }
            Err(error) => assert_eq!(actual.unwrap_err(), error, "{value}"),
        }
    }
}

#[test]
fn dotted_prim_types_preserve_source_and_emit_compact_names() {
    for name in ["Foo.Bar.Baz", "Foo /* . */ . Bar. /* a */ Baz"] {
        let text = std::format!("#usda 1.0\ndef {name} \"World\" {{}}\n");
        assert!(compare("dotted type", &text));
        let tokens = TokenInterner::default();
        let paths = PathInterner::default();
        let read = usda::read_usda(&text, LayerId(1), &tokens, &paths, &mut NoAssets);
        assert!(!read.has_errors());
        let saved = usda::save_usda(&read.emitted.layer, &tokens, &paths).unwrap();
        assert!(saved.contains("def Foo.Bar.Baz \"World\""), "{saved}");
    }
    for name in [
        "Foo..Bar",
        ".Foo",
        "Foo.",
        "Foo.3bar",
        "Foo\n.Bar",
        "Foo.\nBar",
    ] {
        let text = std::format!("#usda 1.0\ndef {name} \"World\" {{}}\n");
        assert!(!compare("malformed type", &text), "{text}");
    }
}

#[test]
fn scalar_layer_metadata_agrees_with_full_lowering() {
    assert!(compare(
        "layer metadata",
        r#"#usda 1.0
(
    "a bare comment"
    defaultPrim /* name */ = "A"
    doc = "Documentation"
    metersPerUnit = 0.01
    upAxis = "Y"
    customLayerData = { string author = "B" }
)
def "A" {}
"#
    ));
}

#[test]
fn direct_prim_import_releases_metadata_before_descending() {
    fn peak(depth: usize) -> usize {
        let mut text = String::from("#usda 1.0\n");
        for i in 0..depth {
            text.push_str(&std::format!(
                r#"def /* note */ A . B "P{i}" (kind = "component") {{
"#
            ));
        }
        text.push_str("float x = 1\n");
        text.push_str(&"}\n".repeat(depth));
        assert!(compare("nested prim metadata", &text));
        super::read(
            &text,
            LayerId(1),
            &TokenInterner::default(),
            &PathInterner::default(),
            &mut NoAssets,
        )
        .unwrap()
        .stats
        .syntax_nodes
    }
    assert_eq!(peak(1), peak(32));
}
