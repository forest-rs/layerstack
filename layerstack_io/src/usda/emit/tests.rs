// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

    use super::*;
    use crate::usda::parser::parse_cst;

    use alloc::vec;
    use layerstack::property::{PropertyEntry, PropertySpec, Variability};

    /// The authored attribute default of `name`.
    fn attr_default<'a>(properties: &'a [PropertyEntry], name: &TokenId) -> Option<&'a Value> {
        entries::property(properties, *name)?.default.as_ref()
    }

    /// The authored property `name`.
    fn prop<'a>(properties: &'a [PropertyEntry], name: &TokenId) -> &'a PropertySpec {
        entries::property(properties, *name).expect("property authored")
    }
    use layerstack::interner::TokenInterner;
    use layerstack::path::PathInterner;

    #[test]
    fn wide_child_list_preserves_first_occurrences_across_the_index_threshold() {
        let tokens = TokenInterner::default();
        let names: Vec<_> = (0..32).map(|i| tokens.intern(format!("C{i}"))).collect();
        let mut children = Vec::new();
        let mut seen = ChildNames::default();
        for &name in &names {
            seen.append(&mut children, name);
            seen.append(&mut children, names[0]);
            seen.append(&mut children, name);
        }
        assert_eq!(children, names);
    }

    /// Stub resolver that assigns incrementing layer IDs.
    struct StubResolver {
        next_id: u64,
    }

    impl StubResolver {
        fn new() -> Self {
            Self { next_id: 100 }
        }
    }

    impl AssetResolver for StubResolver {
        fn resolve(
            &mut self,
            _asset_path: &str,
            _anchor: Option<LayerId>,
            _tokens: &TokenInterner,
            _paths: &PathInterner,
        ) -> Result<ResolvedAsset, AssetResolveError> {
            let id = LayerId(self.next_id);
            self.next_id += 1;
            Ok(ResolvedAsset {
                layer_id: id,
                resolved_path: Arc::from("stub"),
                layer: Some(Layer::new(id)),
            })
        }

        fn resolved_path(&self, _id: LayerId) -> Option<&str> {
            None
        }
    }

    /// Helper: parse source through CST → AST → emit.
    fn emit_source(src: &str) -> (EmitResult, TokenInterner, PathInterner) {
        let cst = parse_cst(src);
        assert!(
            cst.diagnostics.is_empty(),
            "CST errors: {:?}",
            cst.diagnostics
        );
        let ast_result = crate::usda::lower::lower(&cst.tree, src);
        assert!(
            ast_result.diagnostics.is_empty(),
            "AST errors: {:?}",
            ast_result.diagnostics
        );
        let tokens = TokenInterner::default();
        let paths = PathInterner::default();
        let mut resolver = StubResolver::new();
        let result = emit(
            &ast_result.layer,
            LayerId(1),
            &tokens,
            &paths,
            &mut resolver,
        );
        (result, tokens, paths)
    }

    /// An explicit or `add` `variantSets` creates an empty set spec for
    /// each name it lists, as OpenUSD's text parser does; the other forms
    /// create none, and every form is kept as authored.
    ///
    /// Spec: AOUSD Core §7.6.2.3.5 (`variantSetNames`).
    #[test]
    fn explicit_and_added_variant_sets_declare_set_specs() {
        let src = "\
#usda 1.0
def \"P\" (
    variantSets = \"a\"
)
{
}

def \"Q\" (
    add variantSets = \"b\"
    prepend variantSets = \"c\"
    append variantSets = \"d\"
    delete variantSets = \"e\"
)
{
}
";
        let (result, tokens, paths) = emit_source(src);
        let spec = |path: &str| {
            let id = paths
                .lookup(&Path::parse_absolute(path, &tokens).unwrap())
                .unwrap();
            result.layer.prim(id).unwrap()
        };
        let [a, b, c, d, e] = ["a", "b", "c", "d", "e"].map(|name| tokens.intern(name));
        let (p, q) = (spec("/P"), spec("/Q"));
        assert_eq!(*p.variant_set_names(), ListOp::explicit(vec![a]));
        assert_eq!(
            *q.variant_set_names(),
            ListOp::added(vec![b])
                .with_prepended(vec![c])
                .with_appended(vec![d])
                .with_deleted(vec![e])
        );
        assert!(p.variant_sets()[&a].variants.is_empty());
        let mut declared: Vec<_> = q.variant_sets().keys().copied().collect();
        declared.sort();
        assert_eq!(declared, [b]);
    }

    #[test]
    fn emit_simple_prim() {
        let (result, tokens, paths) = emit_source("#usda 1.0\ndef Xform \"root\" {\n}\n");
        let root_path = Path::parse_absolute("/root", &tokens).unwrap();
        let root_id = paths.lookup(&root_path).expect("root path interned");
        let spec = result.layer.prim(root_id).expect("root prim");
        assert_eq!(spec.specifier, Some(Specifier::Def));
    }

    #[test]
    fn emit_nested_prims() {
        let src = "\
#usda 1.0
def \"A\" {
    def \"B\" {
    }
}
";
        let (result, tokens, paths) = emit_source(src);
        let a_path = Path::parse_absolute("/A", &tokens).unwrap();
        let a_id = paths.lookup(&a_path).expect("/A interned");
        let a_spec = result.layer.prim(a_id).expect("prim /A");
        let b_tok = tokens.intern("B");
        assert!(a_spec.authored_children.contains(&b_tok));

        let b_path = Path::parse_absolute("/A/B", &tokens).unwrap();
        let b_id = paths.lookup(&b_path).expect("/A/B interned");
        assert!(result.layer.prims().contains_key(&b_id));
    }

    #[test]
    fn emit_attribute_int() {
        let src = "#usda 1.0\ndef \"A\" {\n    int x = 42\n}\n";
        let (result, tokens, paths) = emit_source(src);
        let a_path = Path::parse_absolute("/A", &tokens).unwrap();
        let a_id = paths.lookup(&a_path).expect("/A");
        let spec = result.layer.prim(a_id).unwrap();
        let x_tok = tokens.intern("x");
        assert_eq!(
            attr_default(&spec.properties, &x_tok),
            Some(&(Value::Int(42)))
        );
    }

    /// OpenUSD's text parser makes relative path expression defaults
    /// absolute at their prim (`_SetDefault`), and leaves time samples and
    /// metadata as written.
    #[test]
    fn relative_expression_defaults_are_made_absolute() {
        let src = "#usda 1.0\ndef \"A\" (\n    customData = {\n        pathExpression m = \"B\"\n    }\n)\n{\n    pathExpression e = \"B ../C /D\"\n    pathExpression[] es = [\"B\", \"/D\"]\n    pathExpression s.timeSamples = {\n        1: \"B\",\n    }\n}\n";
        let (result, tokens, paths) = emit_source(src);
        let a_path = Path::parse_absolute("/A", &tokens).unwrap();
        let spec = result.layer.prim(paths.lookup(&a_path).unwrap()).unwrap();
        let expression = |text: &str| Value::PathExpression(text.into());
        assert_eq!(
            attr_default(&spec.properties, &tokens.intern("e")),
            Some(&expression("/A/B /C /D"))
        );
        assert_eq!(
            attr_default(&spec.properties, &tokens.intern("es")),
            Some(&Value::Array(vec![expression("/A/B"), expression("/D")]))
        );
        let samples = spec
            .properties
            .iter()
            .find(|entry| entry.name == tokens.intern("s"))
            .and_then(|entry| entry.spec.time_samples.get())
            .unwrap();
        assert_eq!(samples, &[(1.0, expression("B"))][..]);
        let custom_data = tokens.intern("customData");
        let Some(FieldValue::Value(Value::Dictionary(entries))) =
            entries::field(&spec.fields, custom_data)
        else {
            panic!("customData");
        };
        assert_eq!(entries[0].1, FieldValue::Value(expression("B")));
    }

    #[test]
    fn emit_attribute_double() {
        let src = "#usda 1.0\ndef \"A\" {\n    double y = 2.5\n}\n";
        let (result, tokens, paths) = emit_source(src);
        let a_path = Path::parse_absolute("/A", &tokens).unwrap();
        let a_id = paths.lookup(&a_path).unwrap();
        let spec = result.layer.prim(a_id).unwrap();
        let y_tok = tokens.intern("y");
        assert_eq!(
            attr_default(&spec.properties, &y_tok),
            Some(&(Value::Double(2.5)))
        );
    }

    #[test]
    fn emit_sublayers() {
        let src = "\
#usda 1.0
(
    subLayers = [
        @./sub.usd@
    ]
)
";
        let (result, _, _) = emit_source(src);
        assert_eq!(result.layer.sublayers().len(), 1);
        assert_eq!(
            result.layer.sublayers()[0],
            SublayerEntry::with_asset(LayerId(100), "./sub.usd", LayerOffset::IDENTITY),
            "the authored asset path is kept"
        );
        assert_eq!(result.resolved_layers.len(), 1);
    }

    #[test]
    fn emit_inherits() {
        let src = "#usda 1.0\ndef \"A\" (\n    inherits = </B>\n) {\n}\n";
        let (result, tokens, paths) = emit_source(src);
        let a_path = Path::parse_absolute("/A", &tokens).unwrap();
        let a_id = paths.lookup(&a_path).unwrap();
        let spec = result.layer.prim(a_id).unwrap();
        assert!(spec.inherits().explicit.is_some());
        let b_path = Path::parse_absolute("/B", &tokens).unwrap();
        let b_id = paths.lookup(&b_path).expect("/B");
        assert_eq!(spec.inherits().explicit.as_ref().unwrap(), &[b_id]);
    }

    #[test]
    fn a_layer_without_arcs_is_noted_as_authoring_none() {
        let (result, ..) =
            emit_source("#usda 1.0\ndef \"A\" (inherits = </B>) {\n    def \"C\" {}\n}\n");
        assert!(result.layer.known_without_reference_arcs());
        // An arc in a nested variant branch, or on a prim, is one.
        for src in [
            "#usda 1.0\ndef \"A\" (prepend references = @./ref.usd@) {}\n",
            "#usda 1.0\ndef \"A\" (payload = @./p.usd@) {}\n",
            "#usda 1.0\ndef \"A\" (variantSets = \"v\") {\n    variantSet \"v\" = {\n        \"x\" (variantSets = \"w\") {\n            variantSet \"w\" = {\n                \"y\" (payload = @./p.usd@) {}\n            }\n        }\n    }\n}\n",
        ] {
            let (result, ..) = emit_source(src);
            assert!(!result.layer.known_without_reference_arcs(), "{src}");
        }
    }

    #[test]
    fn emit_references() {
        let src = "#usda 1.0\ndef \"A\" (\n    prepend references = @./ref.usd@\n) {\n}\n";
        let (result, tokens, paths) = emit_source(src);
        let a_path = Path::parse_absolute("/A", &tokens).unwrap();
        let a_id = paths.lookup(&a_path).unwrap();
        let spec = result.layer.prim(a_id).unwrap();
        assert_eq!(spec.references.prepend.len(), 1);
        assert_eq!(
            spec.references.prepend[0].source(),
            ReferenceSource::Layer {
                layer: LayerId(100),
                asset_path: Some("./ref.usd"),
            }
        );
    }

    #[test]
    fn emit_variant_selections() {
        let src = "\
#usda 1.0
def \"A\" (
    variants = {
        string shade = \"red\"
    }
) {
}
";
        let (result, tokens, paths) = emit_source(src);
        let a_path = Path::parse_absolute("/A", &tokens).unwrap();
        let a_id = paths.lookup(&a_path).unwrap();
        let spec = result.layer.prim(a_id).unwrap();
        let shade_tok = tokens.intern("shade");
        let red_tok = tokens.intern("red");
        assert_eq!(spec.variant_selection(shade_tok), Some(red_tok));
    }

    #[test]
    fn emit_variant_selections_with_quoted_key() {
        let src = "\
#usda 1.0
def \"A\" (
    variants = {
        string \"shade\" = \"red\"
    }
) {
}
";
        let (result, tokens, paths) = emit_source(src);
        let a_path = Path::parse_absolute("/A", &tokens).unwrap();
        let a_id = paths.lookup(&a_path).unwrap();
        let spec = result.layer.prim(a_id).unwrap();
        let shade_tok = tokens.intern("shade");
        let red_tok = tokens.intern("red");
        assert_eq!(spec.variant_selection(shade_tok), Some(red_tok));
    }

    #[test]
    fn emit_variant_set_with_fields() {
        let src = "\
#usda 1.0
def \"A\" {
    variantSet \"color\" = {
        \"red\" {
            int r = 255
        }
        \"blue\" {
            int r = 0
        }
    }
}
";
        let (result, tokens, paths) = emit_source(src);
        let a_path = Path::parse_absolute("/A", &tokens).unwrap();
        let a_id = paths.lookup(&a_path).unwrap();
        let spec = result.layer.prim(a_id).unwrap();
        let color_tok = tokens.intern("color");
        assert!(spec.variant_sets().contains_key(&color_tok));
        let vs = spec.variant_sets().get(&color_tok).unwrap();
        let red_tok = tokens.intern("red");
        let blue_tok = tokens.intern("blue");
        assert!(vs.variants.contains_key(&red_tok));
        assert!(vs.variants.contains_key(&blue_tok));
        let r_tok = tokens.intern("r");
        assert_eq!(
            attr_default(&vs.variants.get(&red_tok).unwrap().properties, &r_tok),
            Some(&(Value::Int(255)))
        );
        assert_eq!(
            attr_default(&vs.variants.get(&blue_tok).unwrap().properties, &r_tok),
            Some(&(Value::Int(0)))
        );
    }

    #[test]
    fn empty_variant_names_drop_their_statement() {
        // OpenUSD reads the statement into a variant spec at the set's own
        // path and never lists the set, so its layer holds none of it.
        let src = "#usda 1.0\ndef \"A\"\n{\n    variantSet \"v\" = {\n        \"\" {\n        }\n        \"x\" {\n            int r = 1\n        }\n    }\n}\n";
        let (result, tokens, paths) = emit_source(src);
        assert!(!result.rejected);
        assert!(
            result
                .diagnostics
                .iter()
                .all(|d| d.severity == crate::usda::diagnostic::Severity::Warning),
            "{:?}",
            result.diagnostics
        );
        assert_eq!(result.diagnostics.len(), 1);
        let a = paths
            .lookup(&Path::parse_absolute("/A", &tokens).unwrap())
            .unwrap();
        assert!(result.layer.prim(a).unwrap().variant_sets().is_empty());
    }

    #[test]
    fn emit_reorder_name_children() {
        let src = "\
#usda 1.0
def \"A\" {
    reorder nameChildren = [\"B\", \"C\"]
}
";
        let (result, tokens, paths) = emit_source(src);
        let a_path = Path::parse_absolute("/A", &tokens).unwrap();
        let a_id = paths.lookup(&a_path).unwrap();
        let spec = result.layer.prim(a_id).unwrap();
        let b = tokens.intern("B");
        let c = tokens.intern("C");
        assert_eq!(spec.prim_order(), Some(&[b, c][..]));
    }

    #[test]
    fn emit_time_samples() {
        let src = "\
#usda 1.0
def \"A\" {
    float x.timeSamples = {
        1: 10.0,
        2: 20.0,
    }
}
";
        let (result, tokens, paths) = emit_source(src);
        let a_path = Path::parse_absolute("/A", &tokens).unwrap();
        let a_id = paths.lookup(&a_path).unwrap();
        let spec = result.layer.prim(a_id).unwrap();
        let x_tok = tokens.intern("x");
        if let Some(ts) = prop(&spec.properties, &x_tok).time_samples.get() {
            assert_eq!(ts.len(), 2);
            assert!((ts[0].0 - 1.0).abs() < 1e-10);
            assert_eq!(ts[0].1, Value::Float(10.0));
            assert!((ts[1].0 - 2.0).abs() < 1e-10);
            assert_eq!(ts[1].1, Value::Float(20.0));
        } else {
            panic!("expected TimeSamples");
        }
    }

    #[test]
    fn emit_keeps_blocked_time_samples() {
        let src = "\
#usda 1.0
def \"A\" {
    float x.timeSamples = {
        1: 10.0,
        2: None,
        3: 30.0,
    }
}
";
        let (result, tokens, paths) = emit_source(src);
        let a_path = Path::parse_absolute("/A", &tokens).unwrap();
        let a_id = paths.lookup(&a_path).unwrap();
        let spec = result.layer.prim(a_id).unwrap();
        let x_tok = tokens.intern("x");
        let Some(ts) = prop(&spec.properties, &x_tok).time_samples.get() else {
            panic!("expected TimeSamples");
        };
        assert_eq!(
            ts,
            &vec![
                (1.0, Value::Float(10.0)),
                (2.0, Value::Blocked),
                (3.0, Value::Float(30.0)),
            ],
            "a `None` sample blocks from its time on, so it must stay in the series"
        );
    }

    #[test]
    fn emit_relocates_reads_layer_metadata() {
        // Spec: AOUSD Core §16.2.18.5. Entries are kept in authored order,
        // relative paths are anchored at the pseudo-root, and `<>` removes
        // the source.
        let src = "\
#usda 1.0
(
    relocates = {
        </Rig/Anim>: </Anim>,
        <Rig/Other>: <>,
        </Rig/Deep>: </Rig/Anim/Deep>
    }
)
def \"Rig\" {
}
";
        let (result, tokens, paths) = emit_source(src);
        assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
        let path = |text: &str| {
            paths
                .lookup(&Path::parse_absolute(text, &tokens).unwrap())
                .unwrap()
        };
        assert_eq!(
            result.layer.relocates(),
            [
                layerstack::Relocate {
                    source: path("/Rig/Anim"),
                    target: Some(path("/Anim")),
                },
                layerstack::Relocate {
                    source: path("/Rig/Other"),
                    target: None,
                },
                layerstack::Relocate {
                    source: path("/Rig/Deep"),
                    target: Some(path("/Rig/Anim/Deep")),
                },
            ]
        );
    }

    #[test]
    fn emit_relocates_rejects_non_prim_paths() {
        // OpenUSD rejects a layer whose relocates name a variant selection
        // or a property; the entry is reported and dropped.
        let src = "\
#usda 1.0
(
    relocates = {
        </Rig{v=a}Anim>: </Anim>,
        </Rig/Anim>: </Anim.attr>,
        </Rig/Keep>: </Keep>
    }
)
def \"Rig\" {
}
";
        let (result, _tokens, _paths) = emit_source(src);
        assert_eq!(result.diagnostics.len(), 2, "one diagnostic per bad entry");
        let first = &result.diagnostics[0];
        assert_eq!(first.severity, crate::usda::diagnostic::Severity::Error);
        assert_eq!(first.span.text(src), "</Rig{v=a}Anim>: </Anim>");
        assert_eq!(result.layer.relocates().len(), 1);
        assert_eq!(result.layer.prims().len(), 2, "pseudo-root and /Rig");
    }

    /// Spec: OpenUSD's text parser rejects the layer (`SdfSchema::IsValid*`);
    /// see the module's "Rejected layers".
    #[test]
    fn emit_rejects_paths_and_names_openusd_refuses() {
        let cases = [
            (
                "def \"A\" (\n    inherits = </B{v=x}C>\n)\n{\n}\n",
                "Inherit paths cannot contain variant selections",
            ),
            (
                "def \"A\" (\n    specializes = </B{v=x}C>\n)\n{\n}\n",
                "Specializes paths cannot contain variant selections",
            ),
            (
                "def \"A\" (\n    references = </B{v=x}C>\n)\n{\n}\n",
                "Reference paths cannot contain variant selections",
            ),
            (
                "def \"A\" (\n    payload = </B{v=x}C>\n)\n{\n}\n",
                "Payload paths cannot contain variant selections",
            ),
            (
                "(\n    relocates = {\n        </B{v=x}C>: </B/D>\n    }\n)\n",
                "'/B{v=x}C' is not a valid relocates source path",
            ),
            (
                "def \"A\"\n{\n    rel r = </B{v=x}C>\n}\n",
                "Relationship target paths cannot contain variant selections",
            ),
            (
                "def \"A\" (\n    variantSets = \"v\"\n)\n{\n    variantSet \"v\" = {\n        \"x\" {\n            def \"C\"\n            {\n                rel r = <../D>\n            }\n        }\n    }\n}\n",
                "Relationship target paths cannot contain variant selections",
            ),
            (
                "def \"A\"\n{\n    int x.connect = </B{v=x}C.y>\n}\n",
                "'/B{v=x}C.y' is not a valid prim or property scene path",
            ),
            (
                "def \"A\" (\n    inherits = </>\n)\n{\n}\n",
                "'/' is not a valid prim path",
            ),
            (
                "def \"A\" (\n    inherits = <>\n)\n{\n}\n",
                "'' is not a valid prim path",
            ),
            (
                "def \"A\" (\n    inherits = <..>\n)\n{\n}\n",
                "Inherit paths must be absolute prim paths",
            ),
            (
                "def \"A\" (\n    specializes = </B.c>\n)\n{\n}\n",
                "'/B.c' is not a valid prim path",
            ),
            (
                "def \"A\" (\n    references = <../B>\n)\n{\n}\n",
                "Reference prim path <../B> must be either empty or an absolute prim path",
            ),
            (
                "def \"A\" (\n    payload = @a.usda@</>\n)\n{\n}\n",
                "'/' is not a valid prim path",
            ),
            (
                "def \"A\"\n{\n    rel r = <>\n}\n",
                "Relationship target paths must be absolute prim, property or mapper paths",
            ),
            (
                "def \"A\"\n{\n    rel r = </>\n}\n",
                "Relationship target paths must be absolute prim, property or mapper paths",
            ),
            (
                "def \"A\"\n{\n    int x.connect = <..>\n}\n",
                "Connection paths must be absolute prim or property paths",
            ),
            ("def \"A/B\"\n{\n}\n", "'A/B' is not a valid prim name"),
            ("def \"a b\"\n{\n}\n", "'a b' is not a valid prim name"),
            ("def \"1a\"\n{\n}\n", "'1a' is not a valid prim name"),
            ("def \"a\x10\"\n{\n}\n", "'a\x10' is not a valid prim name"),
            (
                "def \"A\"\n{\n    def \"\"\n    {\n    }\n}\n",
                "'' is not a valid prim name",
            ),
            (
                "def \"A\" (\n    variantSets = \"v\"\n)\n{\n    variantSet \"v\" = {\n        \"x\" {\n            def \"\"\n            {\n            }\n        }\n    }\n}\n",
                "'' is not a valid prim name",
            ),
        ];
        for (body, message) in cases {
            let src = format!("#usda 1.0\n{body}");
            let (result, _tokens, _paths) = emit_source(&src);
            assert!(result.rejected, "{src}");
            assert!(
                result
                    .diagnostics
                    .iter()
                    .any(|d| d.message.starts_with(message)),
                "{src}: {:?}",
                result.diagnostics
            );
        }
    }

    /// A relative target that climbs out of every variant branch, and a
    /// relative connection inside one, are not rejected.
    #[test]
    fn emit_keeps_relative_paths_outside_variant_selections() {
        let src = "#usda 1.0
def \"A\" (
    variantSets = \"v\"
)
{
    variantSet \"v\" = {
        \"x\" {
            def \"C\"
            {
                rel r = <../../D>
                int x
                int x.connect = <.y>
            }
        }
    }
}
";
        let (result, tokens, paths) = emit_source(src);
        assert!(!result.rejected, "{:?}", result.diagnostics);
        // `<../../D>` climbs `C` and the selection `{v=x}` of `/A{v=x}C`:
        // `/A/D`. The connection is anchored at `/A/C`.
        let child = Path::parse_absolute("/A/C", &tokens).unwrap();
        let spec = result
            .layer
            .prim_specs(paths.lookup(&child).unwrap())
            .next()
            .expect("branch spec of /A/C");
        let (r, x) = (tokens.intern("r"), tokens.intern("x"));
        let targets = |name| {
            let op = spec.property(name).unwrap().targets.clone().unwrap();
            op.explicit
                .unwrap()
                .iter()
                .map(|target| target.display(&paths, &tokens))
                .collect::<Vec<_>>()
        };
        assert_eq!(targets(r), ["/A/D"]);
        assert_eq!(targets(x), ["/A/C.y"]);
    }

    #[test]
    fn emit_relationship() {
        let src = "#usda 1.0\ndef \"A\" {\n    rel target = </B>\n}\n";
        let (result, tokens, paths) = emit_source(src);
        let a_path = Path::parse_absolute("/A", &tokens).unwrap();
        let a_id = paths.lookup(&a_path).unwrap();
        let spec = result.layer.prim(a_id).unwrap();
        let target_tok = tokens.intern("target");
        let rel = prop(&spec.properties, &target_tok);
        assert!(rel.is_relationship());
        assert!(rel.targets.is_some());
    }

    #[test]
    fn emit_connection_in_variant_child() {
        let src = "\
#usda 1.0
def \"A\" (
    add variantSets = [\"v\"]
    variants = {
        string v = \"on\"
    }
)
{
    variantSet \"v\" = {
        \"on\" {
            over \"Rig\"
            {
                add double focalLength.connect = </A/Lens.focalLength>
            }
        }
    }
}
";
        let (result, tokens, paths) = emit_source(src);
        // The `over "Rig"` inside the variant should produce a PrimSpec at /A/Rig.
        let rig_path = Path::parse_absolute("/A/Rig", &tokens).unwrap();
        let rig_id = paths.lookup(&rig_path).expect("/A/Rig interned");
        let spec = result.layer.prim(rig_id).expect("prim /A/Rig");
        let connect_key = tokens.intern("focalLength");
        let attr = prop(&spec.properties, &connect_key);
        assert!(
            attr.targets.is_some(),
            "expected connection paths, got {attr:?}"
        );
    }

    #[test]
    fn emit_blocked_value() {
        let src = "#usda 1.0\ndef \"A\" {\n    int x = None\n}\n";
        let (result, tokens, paths) = emit_source(src);
        let a_path = Path::parse_absolute("/A", &tokens).unwrap();
        let a_id = paths.lookup(&a_path).unwrap();
        let spec = result.layer.prim(a_id).unwrap();
        let x_tok = tokens.intern("x");
        assert_eq!(
            attr_default(&spec.properties, &x_tok),
            Some(&(Value::Blocked))
        );
    }

    #[test]
    fn emit_directly_nested_variant_sets() {
        // Simplified version of the DirectlyNestedVariants case from
        // the BasicNestedVariants conformance fixture.
        let src = r##"#usda 1.0
def Scope "D" (
    add variantSets = ['standin']
    variants = {
        string shadingVariant = "spooky"
        string standin = "anim"
    }
)
{
    variantSet "standin" = {
        "anim" (
            add variantSets = ['shadingVariant']
        ) {
            variantSet "shadingVariant" = {
                "default" {
                    def Cone "anim_default_cone"
                    {
                    }
                }
                "spooky" {
                    def Sphere "anim_spooky_sphere"
                    {
                    }
                }
            }
        }
    }
}
"##;
        let (result, mut tokens, paths) = emit_source(src);
        let d_path = Path::parse_absolute("/D", &tokens).unwrap();
        let d_id = paths.lookup(&d_path).unwrap();
        let d_spec = result.layer.prim(d_id).unwrap();

        let standin_tok = tokens.intern("standin");
        let shading_tok = tokens.intern("shadingVariant");
        let anim_tok = tokens.intern("anim");
        let default_tok = tokens.intern("default");
        let spooky_tok = tokens.intern("spooky");

        // The prim spec holds `standin`; `shadingVariant` is nested in the
        // `anim` branch's variant spec (`/D{standin=anim}{shadingVariant=}`).
        assert_eq!(d_spec.variant_set_names().add, [standin_tok]);
        assert!(!d_spec.variant_sets().contains_key(&shading_tok));
        let anim_variant = d_spec
            .variant_spec(&[(standin_tok, anim_tok)])
            .expect("anim variant");
        assert_eq!(anim_variant.variant_set_names.add, [shading_tok]);
        let shading_vs = anim_variant
            .variant_sets
            .get(&shading_tok)
            .expect("shadingVariant nested in standin=anim");
        assert!(shading_vs.variants.contains_key(&default_tok));
        assert!(shading_vs.variants.contains_key(&spooky_tok));

        // anim_default_cone is in shadingVariant=default
        let cone_tok = tokens.intern("anim_default_cone");
        let default_variant = shading_vs.variants.get(&default_tok).unwrap();
        assert!(default_variant.authored_children.contains(&cone_tok));

        // anim_spooky_sphere is in shadingVariant=spooky
        let sphere_tok = tokens.intern("anim_spooky_sphere");
        let spooky_variant = shading_vs.variants.get(&spooky_tok).unwrap();
        assert!(spooky_variant.authored_children.contains(&sphere_tok));

        // Each child's prim spec records both branches enclosing it:
        // standin=anim, then its own shadingVariant branch.
        let site = |set, variant| VariantSelectionSite {
            host_path: d_id,
            set,
            variant,
        };
        let branch_sites = |name: &str, tokens: &TokenInterner| {
            let path = Path::parse_absolute(&format!("/D/{name}"), tokens).unwrap();
            let specs: Vec<_> = result
                .layer
                .prim_specs(paths.lookup(&path).unwrap())
                .map(|spec| spec.outer_variant_sites().to_vec())
                .collect();
            specs
        };
        assert_eq!(
            branch_sites("anim_default_cone", &mut tokens),
            [vec![
                site(standin_tok, anim_tok),
                site(shading_tok, default_tok)
            ]]
        );
        assert_eq!(
            branch_sites("anim_spooky_sphere", &mut tokens),
            [vec![
                site(standin_tok, anim_tok),
                site(shading_tok, spooky_tok)
            ]]
        );

        // The outer branch lists only its own children.
        assert!(anim_variant.authored_children.is_empty());
    }

    #[test]
    fn emit_triple_nested_variant_sets() {
        // Full DirectlyNestedVariants case: standin → shadingVariant → standin (reused name).
        let src = r##"#usda 1.0
def Scope "D" (
    add variantSets = ['standin']
    variants = {
        string shadingVariant = "spooky"
        string standin = "anim"
    }
)
{
    variantSet "standin" = {
        "anim" (
            add variantSets = ['shadingVariant']
        ) {
            variantSet "shadingVariant" = {
                "default" {
                    def Cone "anim_default_cone"
                    {
                    }
                }
                "spooky" (
                    add variantSets = ['standin']
                ) {
                    def Sphere "anim_spooky_sphere"
                    {
                    }
                    variantSet "standin" = {
                        "anim" {
                            def Sphere "anim_spooky_anim_sphere"
                            {
                            }
                        }
                    }
                }
            }
        }
        "render" (
            add variantSets = ['shadingVariant']
        ) {
            variantSet "shadingVariant" = {
                "default" {
                    def Cube "render_default_cube"
                    {
                    }
                }
                "spooky" {
                    def Cylinder "render_spooky_cylinder"
                    {
                    }
                }
            }
        }
    }
}
"##;
        let (result, mut tokens, paths) = emit_source(src);
        let d_path = Path::parse_absolute("/D", &tokens).unwrap();
        let d_id = paths.lookup(&d_path).unwrap();
        let d_spec = result.layer.prim(d_id).unwrap();

        let [standin, shading, anim, render, default, spooky] = [
            "standin",
            "shadingVariant",
            "anim",
            "render",
            "default",
            "spooky",
        ]
        .map(|name| tokens.intern(name));
        let children = |chain: &[(TokenId, TokenId)], tokens: &TokenInterner| {
            d_spec
                .variant_spec(chain)
                .unwrap_or_else(|| panic!("variant spec at {chain:?}"))
                .authored_children
                .iter()
                .map(|t| String::from(tokens.resolve(*t)))
                .collect::<Vec<_>>()
        };

        assert_eq!(
            d_spec.variant_set_names().add,
            [standin],
            "prim spec's sets"
        );

        // Every branch is a variant spec of its own: the inner
        // `{standin=anim}` does not merge into the outer one, and the two
        // `shadingVariant` sets stay apart.
        let anim_spooky = [(standin, anim), (shading, spooky)];
        let anim_spooky_anim = [(standin, anim), (shading, spooky), (standin, anim)];
        assert!(children(&[(standin, anim)], &tokens).is_empty());
        assert_eq!(
            children(&[(standin, anim), (shading, default)], &tokens),
            ["anim_default_cone"]
        );
        assert_eq!(children(&anim_spooky, &tokens), ["anim_spooky_sphere"]);
        assert_eq!(
            children(&anim_spooky_anim, &tokens),
            ["anim_spooky_anim_sphere"]
        );
        assert_eq!(
            children(&[(standin, render), (shading, spooky)], &tokens),
            ["render_spooky_cylinder"]
        );
        assert_eq!(
            children(&[(standin, render), (shading, default)], &tokens),
            ["render_default_cube"]
        );
        assert_eq!(
            d_spec
                .variant_spec(&anim_spooky)
                .unwrap()
                .variant_set_names
                .add,
            [standin],
            "sets nested in the spooky branch"
        );
        assert_eq!(d_spec.variant_branches().count(), 7);

        // The prim spec of each child records every enclosing branch.
        let site = |set, variant| VariantSelectionSite {
            host_path: d_id,
            set,
            variant,
        };
        let branch_sites = |name: &str, tokens: &TokenInterner| {
            let path = Path::parse_absolute(&format!("/D/{name}"), tokens).unwrap();
            let specs: Vec<_> = result
                .layer
                .prim_specs(paths.lookup(&path).unwrap())
                .map(|spec| spec.outer_variant_sites().to_vec())
                .collect();
            specs
        };
        assert_eq!(
            branch_sites("anim_spooky_anim_sphere", &mut tokens),
            [vec![
                site(standin, anim),
                site(shading, spooky),
                site(standin, anim),
            ]],
            "branches enclosing anim_spooky_anim_sphere"
        );
        assert_eq!(
            branch_sites("anim_spooky_sphere", &mut tokens),
            [vec![site(standin, anim), site(shading, spooky)]],
            "branches enclosing anim_spooky_sphere"
        );
    }

    #[test]
    fn emit_type_name_stored() {
        let src = "#usda 1.0\ndef Xform \"root\" {\n}\n";
        let (result, tokens, paths) = emit_source(src);
        let root_path = Path::parse_absolute("/root", &tokens).unwrap();
        let root_id = paths.lookup(&root_path).expect("root path interned");
        let spec = result.layer.prim(root_id).expect("root prim");
        let xform_tok = tokens.intern("Xform");
        assert_eq!(spec.type_name, Some(xform_tok));
    }

    #[test]
    fn emit_type_name_none_for_untyped() {
        let src = "#usda 1.0\ndef \"root\" {\n}\n";
        let (result, tokens, paths) = emit_source(src);
        let root_path = Path::parse_absolute("/root", &tokens).unwrap();
        let root_id = paths.lookup(&root_path).expect("root path interned");
        let spec = result.layer.prim(root_id).expect("root prim");
        assert_eq!(spec.type_name, None);
    }

    #[test]
    fn emit_type_name_mesh() {
        let src = "#usda 1.0\ndef Mesh \"geo\" {\n}\n";
        let (result, tokens, paths) = emit_source(src);
        let root_path = Path::parse_absolute("/geo", &tokens).unwrap();
        let root_id = paths.lookup(&root_path).expect("geo path interned");
        let spec = result.layer.prim(root_id).expect("geo prim");
        let mesh_tok = tokens.intern("Mesh");
        assert_eq!(spec.type_name, Some(mesh_tok));
    }

    #[test]
    fn emit_instanceable() {
        // Lowercase `true` (Rust-style).
        let src = "#usda 1.0\ndef Xform \"root\" (instanceable = true) {\n}\n";
        let (result, tokens, paths) = emit_source(src);
        let root_path = Path::parse_absolute("/root", &tokens).unwrap();
        let root_id = paths.lookup(&root_path).expect("root path interned");
        let spec = result.layer.prim(root_id).expect("root prim");
        assert_eq!(spec.instanceable, Some(true));
    }

    #[test]
    fn emit_instanceable_capitalized() {
        // Capitalized `True` (Python-style, common in USDA files).
        let src = "#usda 1.0\ndef Xform \"root\" (instanceable = True) {\n}\n";
        let (result, tokens, paths) = emit_source(src);
        let root_path = Path::parse_absolute("/root", &tokens).unwrap();
        let root_id = paths.lookup(&root_path).expect("root path interned");
        let spec = result.layer.prim(root_id).expect("root prim");
        assert_eq!(spec.instanceable, Some(true));
    }

    #[test]
    fn emit_active_false() {
        let src = "#usda 1.0\ndef Xform \"root\" (active = false) {\n}\n";
        let (result, tokens, paths) = emit_source(src);
        let root_path = Path::parse_absolute("/root", &tokens).unwrap();
        let root_id = paths.lookup(&root_path).expect("root path interned");
        let spec = result.layer.prim(root_id).expect("root prim");
        assert_eq!(spec.active, Some(false));
    }

    #[test]
    fn emit_active_true() {
        let src = "#usda 1.0\ndef Xform \"root\" (active = true) {\n}\n";
        let (result, tokens, paths) = emit_source(src);
        let root_path = Path::parse_absolute("/root", &tokens).unwrap();
        let root_id = paths.lookup(&root_path).expect("root path interned");
        let spec = result.layer.prim(root_id).expect("root prim");
        assert_eq!(spec.active, Some(true));
    }

    #[test]
    fn emit_active_capitalized() {
        let src = "#usda 1.0\ndef Xform \"root\" (active = False) {\n}\n";
        let (result, tokens, paths) = emit_source(src);
        let root_path = Path::parse_absolute("/root", &tokens).unwrap();
        let root_id = paths.lookup(&root_path).expect("root path interned");
        let spec = result.layer.prim(root_id).expect("root prim");
        assert_eq!(spec.active, Some(false));
    }

    #[test]
    fn emit_prepend_api_schemas_produces_token_listop() {
        let src = "#usda 1.0\n\
                   def Mesh \"card\" (\n\
                       prepend apiSchemas = [\"MaterialBindingAPI\"]\n\
                   ) {\n}\n";
        let (result, tokens, paths) = emit_source(src);
        let card_path = Path::parse_absolute("/card", &tokens).unwrap();
        let card_id = paths.lookup(&card_path).expect("card path interned");
        let spec = result.layer.prim(card_id).expect("card prim");

        let api_tok = tokens.intern("apiSchemas");
        let field = entries::field(&spec.fields, api_tok).expect("apiSchemas field");
        match field {
            FieldValue::TokenListOp(listop) => {
                assert!(listop.explicit.is_none(), "should not be explicit");
                assert_eq!(listop.prepend.len(), 1);
                let mat_tok = tokens.intern("MaterialBindingAPI");
                assert_eq!(listop.prepend[0], mat_tok);
                assert!(listop.append.is_empty());
                assert!(listop.delete.is_empty());
            }
            other => panic!("expected TokenListOp, got {:?}", other),
        }
    }

    #[test]
    fn emit_default_prim() {
        let src = "#usda 1.0\n(\n    defaultPrim = \"Root\"\n)\n\ndef Xform \"Root\"\n{\n}\n";
        let (result, tokens, _paths) = emit_source(src);
        assert_eq!(
            result.layer.default_prim(),
            Some(tokens.intern("Root")),
            "defaultPrim is read from layer metadata"
        );
    }

    #[test]
    fn emit_dictionary_metadata() {
        let src = "\
#usda 1.0
def \"A\" (
    customData = {
        string foo = \"bar\"
        int count = 42
    }
) {
}
";
        let (result, tokens, _paths) = emit_source(src);
        let a_path = Path::parse_absolute("/A", &tokens).unwrap();
        let a_id = _paths.lookup(&a_path).expect("/A");
        let spec = result.layer.prim(a_id).unwrap();
        let cd_tok = tokens.intern("customData");
        let field = entries::field(&spec.fields, cd_tok).expect("customData field");
        match field {
            FieldValue::Value(Value::Dictionary(entries)) => {
                assert_eq!(entries.len(), 2);
                assert_eq!(&*entries[0].0, "foo");
                assert_eq!(entries[0].1, Value::String(Arc::from("bar")).into());
                assert_eq!(&*entries[1].0, "count");
                assert_eq!(entries[1].1, Value::Int(42).into());
            }
            other => panic!("expected Dictionary, got {:?}", other),
        }
    }

    #[test]
    fn emit_nested_dictionary_metadata() {
        let src = "\
#usda 1.0
def \"A\" (
    customData = {
        dictionary inner = {
            double val = 1.5
        }
    }
) {
}
";
        let (result, tokens, _paths) = emit_source(src);
        let a_path = Path::parse_absolute("/A", &tokens).unwrap();
        let a_id = _paths.lookup(&a_path).expect("/A");
        let spec = result.layer.prim(a_id).unwrap();
        let cd_tok = tokens.intern("customData");
        let field = entries::field(&spec.fields, cd_tok).expect("customData field");
        match field {
            FieldValue::Value(Value::Dictionary(entries)) => {
                assert_eq!(entries.len(), 1);
                assert_eq!(&*entries[0].0, "inner");
                match &entries[0].1 {
                    FieldValue::Value(Value::Dictionary(inner)) => {
                        assert_eq!(inner.len(), 1);
                        assert_eq!(&*inner[0].0, "val");
                        assert_eq!(inner[0].1, Value::Double(1.5).into());
                    }
                    other => panic!("expected nested Dictionary, got {:?}", other),
                }
            }
            other => panic!("expected Dictionary, got {:?}", other),
        }
    }

    /// OpenUSD 26.11 refuses an attribute typed `dictionary`, a keyword
    /// of its grammar (`Sdf.Layer.ImportFromString` fails with
    /// "Expected }"), so parsing reports it; recovery still emits the
    /// attribute as declared.
    #[test]
    fn emit_dictionary_attribute() {
        let src = "\
#usda 1.0
def \"A\" {
    dictionary d = {
        string key = \"value\"
    }
}
";
        let cst = parse_cst(src);
        assert_eq!(cst.diagnostics.len(), 1, "{:?}", cst.diagnostics);
        assert_eq!(
            cst.diagnostics[0].message,
            "expected an attribute type, not the keyword `dictionary`"
        );
        let ast_result = crate::usda::lower::lower(&cst.tree, src);
        let tokens = TokenInterner::default();
        let _paths = PathInterner::default();
        let result = emit(
            &ast_result.layer,
            LayerId(1),
            &tokens,
            &_paths,
            &mut StubResolver::new(),
        );
        let a_path = Path::parse_absolute("/A", &tokens).unwrap();
        let a_id = _paths.lookup(&a_path).expect("/A");
        let spec = result.layer.prim(a_id).unwrap();
        let d_tok = tokens.intern("d");
        let field = &FieldValue::Value(
            attr_default(&spec.properties, &d_tok)
                .expect("d field")
                .clone(),
        );
        match field {
            FieldValue::Value(Value::Dictionary(entries)) => {
                assert_eq!(entries.len(), 1);
                assert_eq!(&*entries[0].0, "key");
                assert_eq!(entries[0].1, Value::String(Arc::from("value")).into());
            }
            other => panic!("expected Dictionary, got {:?}", other),
        }
    }

    #[test]
    fn emit_tuple_float3() {
        let src = "#usda 1.0\ndef \"A\" {\n    float3 pos = (1.0, 2.0, 3.0)\n}\n";
        let (result, tokens, _paths) = emit_source(src);
        let a_path = Path::parse_absolute("/A", &tokens).unwrap();
        let a_id = _paths.lookup(&a_path).expect("/A");
        let spec = result.layer.prim(a_id).unwrap();
        let pos_tok = tokens.intern("pos");
        let field = &FieldValue::Value(
            attr_default(&spec.properties, &pos_tok)
                .expect("pos field")
                .clone(),
        );
        match field {
            FieldValue::Value(Value::Vec3f(v)) => {
                assert_eq!(*v, [1.0_f32, 2.0, 3.0]);
            }
            other => panic!("expected Vec3f, got {:?}", other),
        }
    }

    #[test]
    fn emit_array_int() {
        let src = "#usda 1.0\ndef \"A\" {\n    int[] ids = [1, 2, 3]\n}\n";
        let (result, tokens, _paths) = emit_source(src);
        let a_path = Path::parse_absolute("/A", &tokens).unwrap();
        let a_id = _paths.lookup(&a_path).expect("/A");
        let spec = result.layer.prim(a_id).unwrap();
        let ids_tok = tokens.intern("ids");
        let field = &FieldValue::Value(
            attr_default(&spec.properties, &ids_tok)
                .expect("ids field")
                .clone(),
        );
        match field {
            FieldValue::Value(Value::TypedArray(TypedArray::Int(items))) => {
                assert_eq!(items.as_slice(), &[1, 2, 3]);
            }
            other => panic!("expected Array, got {:?}", other),
        }
    }

    #[test]
    fn emit_nested_array() {
        // Array of tuples: float3[] points = [(1, 2, 3), (4, 5, 6)]
        let src = "#usda 1.0\ndef \"A\" {\n    float3[] points = [(1, 2, 3), (4, 5, 6)]\n}\n";
        let (result, tokens, _paths) = emit_source(src);
        let a_path = Path::parse_absolute("/A", &tokens).unwrap();
        let a_id = _paths.lookup(&a_path).expect("/A");
        let spec = result.layer.prim(a_id).unwrap();
        let pts_tok = tokens.intern("points");
        let field = &FieldValue::Value(
            attr_default(&spec.properties, &pts_tok)
                .expect("points field")
                .clone(),
        );
        match field {
            FieldValue::Value(Value::TypedArray(TypedArray::Vec3f(items))) => {
                assert_eq!(items.as_slice(), &[[1.0, 2.0, 3.0], [4.0, 5.0, 6.0]]);
            }
            other => panic!("expected Array of Vec3f, got {:?}", other),
        }
    }

    #[test]
    fn emit_empty_array() {
        let src = "#usda 1.0\ndef \"A\" {\n    int[] empty = []\n}\n";
        let (result, tokens, _paths) = emit_source(src);
        let a_path = Path::parse_absolute("/A", &tokens).unwrap();
        let a_id = _paths.lookup(&a_path).expect("/A");
        let spec = result.layer.prim(a_id).unwrap();
        let empty_tok = tokens.intern("empty");
        let field = &FieldValue::Value(
            attr_default(&spec.properties, &empty_tok)
                .expect("empty field")
                .clone(),
        );
        match field {
            FieldValue::Value(Value::TypedArray(TypedArray::Int(items))) => {
                assert!(items.is_empty());
            }
            other => panic!("expected empty Array, got {:?}", other),
        }
    }

    #[test]
    fn emit_double3() {
        let src = "#usda 1.0\ndef \"A\" {\n    double3 pos = (1.5, 2.5, 3.5)\n}\n";
        let (result, tokens, _paths) = emit_source(src);
        let a_path = Path::parse_absolute("/A", &tokens).unwrap();
        let a_id = _paths.lookup(&a_path).expect("/A");
        let spec = result.layer.prim(a_id).unwrap();
        let pos_tok = tokens.intern("pos");
        let field = &FieldValue::Value(
            attr_default(&spec.properties, &pos_tok)
                .expect("pos field")
                .clone(),
        );
        assert_eq!(*field, FieldValue::Value(Value::Vec3d([1.5, 2.5, 3.5])));
    }

    #[test]
    fn emit_int2() {
        let src = "#usda 1.0\ndef \"A\" {\n    int2 v = (10, 20)\n}\n";
        let (result, tokens, _paths) = emit_source(src);
        let a_path = Path::parse_absolute("/A", &tokens).unwrap();
        let a_id = _paths.lookup(&a_path).expect("/A");
        let spec = result.layer.prim(a_id).unwrap();
        let v_tok = tokens.intern("v");
        let field = &FieldValue::Value(
            attr_default(&spec.properties, &v_tok)
                .expect("v field")
                .clone(),
        );
        assert_eq!(*field, FieldValue::Value(Value::Vec2i([10, 20])));
    }

    #[test]
    fn emit_matrix4d() {
        let src = "#usda 1.0\ndef \"A\" {\n    matrix4d xform = ((1, 0, 0, 0), (0, 1, 0, 0), (0, 0, 1, 0), (0, 0, 0, 1))\n}\n";
        let (result, tokens, _paths) = emit_source(src);
        let a_path = Path::parse_absolute("/A", &tokens).unwrap();
        let a_id = _paths.lookup(&a_path).expect("/A");
        let spec = result.layer.prim(a_id).unwrap();
        let xf_tok = tokens.intern("xform");
        let field = &FieldValue::Value(
            attr_default(&spec.properties, &xf_tok)
                .expect("xform field")
                .clone(),
        );
        let mut expected = [0.0_f64; 16];
        expected[0] = 1.0;
        expected[5] = 1.0;
        expected[10] = 1.0;
        expected[15] = 1.0;
        assert_eq!(
            *field,
            FieldValue::Value(Value::Matrix4d(Box::new(expected)))
        );
    }

    #[test]
    fn emit_color3f_semantic_alias() {
        let src = "#usda 1.0\ndef \"A\" {\n    color3f primvars:displayColor = (1, 0, 0)\n}\n";
        let (result, tokens, _paths) = emit_source(src);
        let a_path = Path::parse_absolute("/A", &tokens).unwrap();
        let a_id = _paths.lookup(&a_path).expect("/A");
        let spec = result.layer.prim(a_id).unwrap();
        let c_tok = tokens.intern("primvars:displayColor");
        let field = &FieldValue::Value(
            attr_default(&spec.properties, &c_tok)
                .expect("displayColor field")
                .clone(),
        );
        assert_eq!(*field, FieldValue::Value(Value::Vec3f([1.0, 0.0, 0.0])));
    }

    #[test]
    fn emit_quatf() {
        // USDA text order: (r, i, j, k) = (1.0, 0.0, 0.0, 0.0)
        // Storage order: [i, j, k, r] = [0.0, 0.0, 0.0, 1.0]
        let src = "#usda 1.0\ndef \"A\" {\n    quatf rot = (1.0, 0.0, 0.0, 0.0)\n}\n";
        let (result, tokens, _paths) = emit_source(src);
        let a_path = Path::parse_absolute("/A", &tokens).unwrap();
        let a_id = _paths.lookup(&a_path).expect("/A");
        let spec = result.layer.prim(a_id).unwrap();
        let rot_tok = tokens.intern("rot");
        let field = &FieldValue::Value(
            attr_default(&spec.properties, &rot_tok)
                .expect("rot field")
                .clone(),
        );
        // Storage is [i, j, k, r]; from (r=1, i=0, j=0, k=0) → [0, 0, 0, 1].
        assert_eq!(
            *field,
            FieldValue::Value(Value::Quatf([0.0, 0.0, 0.0, 1.0]))
        );
    }

    #[test]
    fn attributes_declaring_one_type_share_it() {
        let src = "#usda 1.0\ndef \"A\" {\n    notatype a = 1\n    notatype b\n    \
                   notatype[] c\n    float d\n}\n";
        let (result, tokens, paths) = emit_source(src);
        let a_path = Path::parse_absolute("/A", &tokens).unwrap();
        let spec = result.layer.prim(paths.lookup(&a_path).unwrap()).unwrap();
        let declared = |name: &str| {
            let entry = prop(&spec.properties, &tokens.intern(name));
            entry.type_name.clone().expect("a declared type")
        };
        let (a, b, c) = (declared("a"), declared("b"), declared("c"));
        assert_eq!(a.type_name(), "notatype");
        assert_eq!(a.type_name().as_ptr(), b.type_name().as_ptr());
        assert_eq!(c.type_name(), "notatype[]");
        assert!(c.is_array() && !a.is_array());
        assert_eq!(declared("d"), PropertyType::parse("float").unwrap());
    }

    #[test]
    fn emit_array_edit_value() {
        let src =
            "#usda 1.0\ndef \"A\" {\n    int[] x = edit [write 3 to [0]; append 4; resize 3]\n}\n";
        let (result, tokens, paths) = emit_source(src);
        let a_path = Path::parse_absolute("/A", &tokens).unwrap();
        let a_id = paths.lookup(&a_path).expect("/A");
        let spec = result.layer.prim(a_id).unwrap();
        let x_tok = tokens.intern("x");
        let entry = prop(&spec.properties, &x_tok);

        match entry.default.as_ref().and_then(Value::array_edit_ref) {
            Some(edit) => {
                assert_eq!(edit.ops.len(), 3);
                assert!(matches!(edit.ops[0], ArrayEditOp::Write { .. }));
                assert!(matches!(
                    edit.ops[1],
                    ArrayEditOp::Insert {
                        index: ArrayIndex::End,
                        ..
                    }
                ));
                assert!(matches!(edit.ops[2], ArrayEditOp::Resize { len: 3 }));
            }
            other => panic!("expected array edit value, got {other:?}"),
        }

        let property_type = entry.type_name.as_ref().expect("property type");
        assert!(property_type.is_array());
        assert_eq!(property_type.default_scalar(), &Value::Int(0));
        assert_eq!(
            entry.default.as_ref().unwrap().array_edit_type(),
            Some(property_type)
        );
    }

    #[test]
    fn literal_free_array_edits_retain_native_type_and_property_roles() {
        let src = "#usda 1.0\ndef \"A\" {\n\
            point3f[] points = edit []\n\
            timecode[] clock.timeSamples = {1: edit [resize 2]}\n\
            float[] scalar = edit [erase [0]]\n\
        }\n";
        let (result, tokens, paths) = emit_source(src);
        let a = prim(&result, &tokens, &paths, "/A");
        for (name, expected, storage, prototype) in [
            ("points", "point3f[]", "float3[]", Value::Vec3f([0.0; 3])),
            ("clock", "timecode[]", "timecode[]", Value::TimeCode(0.0)),
            ("scalar", "float[]", "float[]", Value::Float(0.0)),
        ] {
            let property = prop(&a.properties, &tokens.intern(name));
            let value = property
                .default
                .as_ref()
                .or_else(|| {
                    property
                        .time_samples
                        .get()
                        .and_then(|samples| samples.first().map(|(_, v)| v))
                })
                .unwrap();
            let actual = value.array_edit_type().unwrap();
            assert_eq!(actual.type_name(), storage);
            assert_eq!(property.type_name.as_ref().unwrap().type_name(), expected);
            assert_eq!(actual.default_scalar(), &prototype);
            assert!(actual.is_array());
            assert!(value.array_edit_ref().is_some());
        }
    }

    /// Returns the prim spec at `path` from an emit result.
    fn prim<'r>(
        result: &'r EmitResult,
        tokens: &TokenInterner,
        paths: &PathInterner,
        path: &str,
    ) -> &'r PrimSpec {
        let path = Path::parse_absolute(path, tokens).unwrap();
        let id = paths.lookup(&path).expect("path interned");
        result.layer.prim(id).expect("prim spec")
    }

    /// The default and time samples of each attribute of `/P`, by name, and
    /// the number of diagnostics.
    #[allow(clippy::type_complexity, reason = "test helper")]
    fn attribute_values(
        body: &str,
    ) -> (
        Vec<(String, Option<Value>, Option<Vec<(f64, Value)>>)>,
        usize,
    ) {
        let src = alloc::format!("#usda 1.0\ndef \"P\" {{\n{body}\n}}\n");
        let (result, tokens, paths) = emit_source(&src);
        let spec = prim(&result, &tokens, &paths, "/P");
        let values = spec
            .properties
            .iter()
            .map(|entry| {
                (
                    String::from(tokens.resolve(entry.name)),
                    entry.spec.default.clone(),
                    entry.spec.time_samples.get().map(<[_]>::to_vec),
                )
            })
            .collect();
        (values, result.diagnostics.len())
    }

    /// A number given for `bool` is true when nonzero, as OpenUSD 26.11
    /// reads it (`Sdf_ParserHelpers::_GetImpl<bool>`), in scalars, arrays
    /// and time samples.
    #[test]
    fn numbers_for_bool_are_true_when_nonzero() {
        let (values, diagnostics) = attribute_values(
            "    bool a = -0\n    bool b = 2\n    bool c = 1.5\n    bool d = -inf\n    bool e = \
             nan\n    bool f = 0\n    bool[] g = [-0, 2, 0.0, -1]\n    bool h.timeSamples = {\n        \
             1: -0,\n        2: 1.5,\n    }",
        );
        assert_eq!(diagnostics, 0);
        let expect = [
            ("a", Value::Bool(false)),
            ("b", Value::Bool(true)),
            ("c", Value::Bool(true)),
            ("d", Value::Bool(true)),
            ("e", Value::Bool(true)),
            ("f", Value::Bool(false)),
            (
                "g",
                Value::Array(vec![
                    Value::Bool(false),
                    Value::Bool(true),
                    Value::Bool(false),
                    Value::Bool(true),
                ]),
            ),
        ];
        for (name, value) in expect {
            let found = values.iter().find(|v| v.0 == name).unwrap();
            assert_eq!(found.1.as_ref(), Some(&value), "{name}");
        }
        let h = values.iter().find(|v| v.0 == "h").unwrap();
        assert_eq!(
            h.2.as_deref(),
            Some(&[(1.0, Value::Bool(false)), (2.0, Value::Bool(true))][..])
        );
    }

    /// Each number converts to the declared type as OpenUSD 26.11 converts
    /// it (`GfNumericCast`): toward zero for integers, signed zero kept for
    /// floating point.
    #[test]
    fn numbers_convert_to_the_declared_type() {
        let (values, diagnostics) = attribute_values(
            "    int a = 1.5\n    int b = -1.5\n    uint c = 1.5\n    int64 d = 4294967296\n    \
             float e = -0\n    double f = 2\n    timecode g = -0\n    half h = -0\n    uint64 i = \
             1e3\n    float[] j = [1, -0, 1.5]\n    int k.timeSamples = {\n        1: 2.5,\n    }",
        );
        assert_eq!(diagnostics, 0);
        let expect = [
            ("a", Value::Int(1)),
            ("b", Value::Int(-1)),
            ("c", Value::UInt(1)),
            ("d", Value::Int64(4_294_967_296)),
            ("f", Value::Double(2.0)),
            ("h", Value::Half(0x8000)),
            ("i", Value::UInt64(1000)),
        ];
        for (name, value) in expect {
            let found = values.iter().find(|v| v.0 == name).unwrap();
            assert_eq!(found.1.as_ref(), Some(&value), "{name}");
        }
        let signed = |name: &str| {
            values
                .iter()
                .find(|v| v.0 == name)
                .and_then(|v| v.1.clone())
                .unwrap()
        };
        assert!(matches!(signed("e"), Value::Float(z) if z == 0.0 && z.is_sign_negative()));
        assert!(matches!(signed("g"), Value::TimeCode(z) if z == 0.0 && z.is_sign_negative()));
        assert!(matches!(
            signed("j"),
            Value::TypedArray(TypedArray::Float(items)) if matches!(items[..],
                [a, b, c]
                    if a == 1.0 && b.is_sign_negative() && c == 1.5)
        ));
        let k = values.iter().find(|v| v.0 == "k").unwrap();
        assert_eq!(k.2.as_deref(), Some(&[(1.0, Value::Int(2))][..]));
    }

    /// A value OpenUSD 26.11 rejects for the declared type (out of range,
    /// not finite for an integer, or not a number) is reported and not
    /// imported; the other values and samples are kept.
    #[test]
    fn values_that_do_not_convert_are_rejected() {
        let (values, diagnostics) = attribute_values(
            "    uint a = -1\n    int b = inf\n    int c = nan\n    int d = 4294967296\n    int64 e \
             = 1e30\n    float f = true\n    int g = \"3\"\n    int[] h = [1, 1.5e10]\n    float3 i \
             = (1, true, 2)\n    int j.timeSamples = {\n        1: 1e20,\n        2: 3,\n    }\n    \
             double ok = 1",
        );
        assert_eq!(diagnostics, 10);
        for name in ["a", "b", "c", "d", "e", "f", "g", "h", "i"] {
            let found = values.iter().find(|v| v.0 == name).unwrap();
            assert_eq!(found.1, None, "{name}");
        }
        let j = values.iter().find(|v| v.0 == "j").unwrap();
        assert_eq!(j.2.as_deref(), Some(&[(2.0, Value::Int(3))][..]));
        let ok = values.iter().find(|v| v.0 == "ok").unwrap();
        assert_eq!(ok.1, Some(Value::Double(1.0)));
    }

    #[test]
    fn emit_keeps_default_samples_and_connections_together() {
        // Spec: AOUSD Core §7.6.4.2.3 (a value, a connection, or both).
        let src = "\
#usda 1.0
def \"Root\" {
    custom float a = 1
    float a.timeSamples = {
        0: 2,
        1: None,
    }
    float b = 4
    float b.connect = </Root.a>
}
";
        let (result, tokens, paths) = emit_source(src);
        let spec = prim(&result, &tokens, &paths, "/Root");
        let a = prop(&spec.properties, &tokens.intern("a"));
        assert!(a.custom);
        assert_eq!(a.default, Some(Value::Float(1.0)));
        assert_eq!(
            a.time_samples.get(),
            Some(&[(0.0, Value::Float(2.0)), (1.0, Value::Blocked)][..])
        );
        let b = prop(&spec.properties, &tokens.intern("b"));
        assert!(!b.custom);
        assert_eq!(b.default, Some(Value::Float(4.0)));
        assert!(
            b.targets.is_some(),
            "the connection survives next to the value"
        );
    }

    #[test]
    fn emit_property_qualifiers_and_metadata() {
        let src = "\
#usda 1.0
def \"A\" {
    custom uniform token authorship:main:tool = \"painter\" (
        doc = \"Which tool\"
    )
    color3f[] primvars:displayColor = [(1, 0, 0)] (
        \"a comment\"
        colorSpace = \"srgb_texture\"
        customData = {
            string source = \"scan\"
        }
        elementSize = 1
        weight = 0.5
        interpolation = \"constant\"
        limits = {
            dictionary soft = {
                float minimum = 0
            }
        }
    )
    custom rel look:material = </A/Mat> (
        displayName = \"Look\"
    )
}
";
        let (result, tokens, paths) = emit_source(src);
        assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
        let spec = prim(&result, &tokens, &paths, "/A");
        let names: Vec<_> = spec.properties.iter().map(|e| e.name).collect();
        assert_eq!(
            names,
            vec![
                tokens.intern("authorship:main:tool"),
                tokens.intern("primvars:displayColor"),
                tokens.intern("look:material"),
            ],
            "properties keep their authored order"
        );

        let tool = prop(&spec.properties, &tokens.intern("authorship:main:tool"));
        assert!(tool.custom);
        assert_eq!(tool.variability, Variability::Uniform);
        assert_eq!(
            tool.metadata(tokens.intern("documentation")),
            Some(&FieldValue::Value(Value::string("Which tool")))
        );

        let color = prop(&spec.properties, &tokens.intern("primvars:displayColor"));
        assert_eq!(
            color.metadata(tokens.intern("weight")),
            Some(&FieldValue::Value(Value::Float(0.5))),
            "usdSkel weight metadata retains its registered float type"
        );
        assert!(!color.custom);
        assert_eq!(color.variability, Variability::Varying);
        let interpolation = tokens.intern("constant");
        let srgb = tokens.intern("srgb_texture");
        assert_eq!(
            color.metadata(tokens.intern("interpolation")),
            Some(&FieldValue::Value(Value::Token(interpolation))),
            "`interpolation` is a token field"
        );
        assert_eq!(
            color.metadata(tokens.intern("colorSpace")),
            Some(&FieldValue::Value(Value::Token(srgb)))
        );
        assert_eq!(
            color.metadata(tokens.intern("elementSize")),
            Some(&FieldValue::Value(Value::Int(1))),
            "`elementSize` is an int field"
        );
        assert_eq!(
            color.metadata(tokens.intern("comment")),
            Some(&FieldValue::Value(Value::string("a comment")))
        );
        assert!(matches!(
            color.metadata(tokens.intern("customData")),
            Some(FieldValue::Value(Value::Dictionary(_)))
        ));
        assert_eq!(
            color.metadata(tokens.intern("limits")),
            Some(&FieldValue::Value(Value::Dictionary(vec![(
                Arc::from("soft"),
                Value::Dictionary(vec![(Arc::from("minimum"), Value::Float(0.0).into())]).into(),
            )])))
        );

        let rel = prop(&spec.properties, &tokens.intern("look:material"));
        assert!(rel.is_relationship());
        assert!(rel.custom);
        assert_eq!(
            rel.metadata(tokens.intern("displayName")),
            Some(&FieldValue::Value(Value::string("Look")))
        );
    }

    #[test]
    fn emit_prim_metadata_and_property_order() {
        let src = "\
#usda 1.0
def Xform \"A\" (
    \"prim comment\"
    prepend apiSchemas = [\"GeomModelAPI\"]
    append apiSchemas = [\"StudioReviewAPI:main\"]
    displayName = \"The A\"
    doc = \"Documented\"
    hidden = true
    kind = \"component\"
)
{
    float y = 1
    float x = 2
    reorder properties = [\"x\", \"y\"]
}
";
        let (result, tokens, paths) = emit_source(src);
        let spec = prim(&result, &tokens, &paths, "/A");
        let api = tokens.intern("apiSchemas");
        let geom = tokens.intern("GeomModelAPI");
        let review = tokens.intern("StudioReviewAPI:main");
        assert_eq!(
            spec.field(api),
            Some(&FieldValue::from(
                ListOp::prepended(vec![geom]).with_appended(vec![review])
            )),
            "a prepend and an append statement each set their own list"
        );
        assert_eq!(
            spec.field(tokens.intern("comment")),
            Some(&FieldValue::Value(Value::string("prim comment")))
        );
        assert_eq!(
            spec.field(tokens.intern("documentation")),
            Some(&FieldValue::Value(Value::string("Documented")))
        );
        assert_eq!(
            spec.field(tokens.intern("hidden")),
            Some(&FieldValue::Value(Value::Bool(true)))
        );
        assert_eq!(
            spec.field(tokens.intern("displayName")),
            Some(&FieldValue::Value(Value::string("The A")))
        );
        assert_eq!(
            spec.property_order(),
            Some(&[tokens.intern("x"), tokens.intern("y")][..])
        );
    }

    /// A set's variants keep the order their blocks introduce them, as
    /// OpenUSD's text parser creates `variantChildren`; a block naming a
    /// variant again adds to it in place.
    #[test]
    fn emit_variants_in_block_order() {
        let src = "\
#usda 1.0
def \"A\"
{
    variantSet \"v\" = {
        \"zeta\" {
            int x = 1
        }
        \"alpha\" {
        }
    }
    variantSet \"v\" = {
        \"mid\" {
        }
        \"zeta\" {
            int y = 2
        }
    }
}
";
        let (result, tokens, paths) = emit_source(src);
        let spec = prim(&result, &tokens, &paths, "/A");
        let variants = &spec.variant_sets()[&tokens.intern("v")].variants;
        let names: Vec<&str> = variants.keys().map(|name| tokens.resolve(*name)).collect();
        assert_eq!(names, ["zeta", "alpha", "mid"]);
        assert_eq!(variants[&tokens.intern("zeta")].properties.len(), 2);
        assert_eq!(
            variants.allocation_size(),
            3 * size_of::<(TokenId, VariantSpec)>()
        );
    }

    /// Each list-op statement sets its own list, as OpenUSD's parser calls
    /// `SdfListOp::SetItems` per statement: a repeated `prepend` replaces
    /// the earlier one, an explicit statement drops the edits and an edit
    /// statement the explicit list.
    #[test]
    fn each_list_op_statement_sets_its_own_list() {
        let src = "\
#usda 1.0
def \"A\" (
    apiSchemas = [\"X\"]
    prepend apiSchemas = [\"Y\"]
    prepend apiSchemas = [\"Z\"]
    append apiSchemas = [\"W\"]
)
{
    rel r = </B>
    prepend rel r = </C>
    prepend rel s = </B>
    rel s = None
}
";
        let (result, tokens, paths) = emit_source(src);
        let spec = prim(&result, &tokens, &paths, "/A");
        assert_eq!(
            spec.field(tokens.intern("apiSchemas")),
            Some(&FieldValue::from(
                ListOp::prepended(vec![tokens.intern("Z")]).with_appended(vec![tokens.intern("W")])
            ))
        );
        let target = |path: &str| {
            let path = Path::parse_absolute(path, &tokens).unwrap();
            TargetPath::Prim(paths.intern(path))
        };
        let r = prop(&spec.properties, &tokens.intern("r"));
        assert_eq!(
            r.targets.as_deref(),
            Some(&ListOp::prepended(vec![target("/C")]))
        );
        let s = prop(&spec.properties, &tokens.intern("s"));
        assert_eq!(s.targets.as_deref(), Some(&ListOp::explicit(Vec::new())));
    }

    #[test]
    fn emit_explicit_api_schemas_is_a_list_op() {
        let src = "#usda 1.0\ndef \"A\" (\n    apiSchemas = [\"GeomModelAPI\"]\n)\n{\n}\n";
        let (result, tokens, paths) = emit_source(src);
        let spec = prim(&result, &tokens, &paths, "/A");
        let geom = tokens.intern("GeomModelAPI");
        assert_eq!(
            spec.field(tokens.intern("apiSchemas")),
            Some(&FieldValue::from(ListOp::explicit(vec![geom])))
        );
    }

    #[test]
    fn emit_layer_metadata() {
        let src = "\
#usda 1.0
(
    \"layer comment\"
    customLayerData = {
        string author = \"me\"
    }
    defaultPrim = \"A\"
    doc = \"About\"
    metersPerUnit = 1
    timeCodesPerSecond = 24
    upAxis = \"Z\"
)
def \"A\" {
}
";
        let (result, tokens, _paths) = emit_source(src);
        let layer = &result.layer;
        assert_eq!(layer.default_prim(), Some(tokens.intern("A")));
        let z = tokens.intern("Z");
        assert_eq!(
            layer.metadata(tokens.intern("upAxis")),
            Some(&FieldValue::Value(Value::Token(z)))
        );
        assert_eq!(
            layer.metadata(tokens.intern("metersPerUnit")),
            Some(&FieldValue::Value(Value::Double(1.0))),
            "`metersPerUnit` is a double field even when written as an integer"
        );
        assert_eq!(
            layer.metadata(tokens.intern("timeCodesPerSecond")),
            Some(&FieldValue::Value(Value::Double(24.0)))
        );
        assert_eq!(
            layer.metadata(tokens.intern("documentation")),
            Some(&FieldValue::Value(Value::string("About")))
        );
        assert_eq!(
            layer.metadata(tokens.intern("comment")),
            Some(&FieldValue::Value(Value::string("layer comment")))
        );
        assert!(matches!(
            layer.metadata(tokens.intern("customLayerData")),
            Some(FieldValue::Value(Value::Dictionary(_)))
        ));
        assert!(
            layer.metadata(tokens.intern("defaultPrim")).is_none(),
            "`defaultPrim` is kept in its dedicated member only"
        );
    }

    #[test]
    fn emit_reports_attribute_relationship_name_clash() {
        // Spec: AOUSD Core §7.3.3 (properties of one prim share a name space).
        let src = "#usda 1.0\ndef \"A\" {\n    float x = 1\n    rel x = </B>\n}\n";
        let (result, tokens, paths) = emit_source(src);
        assert_eq!(result.diagnostics.len(), 1, "{:?}", result.diagnostics);
        assert_eq!(
            result.diagnostics[0].span.text(src).trim_end(),
            "rel x = </B>"
        );
        let spec = prim(&result, &tokens, &paths, "/A");
        let x = prop(&spec.properties, &tokens.intern("x"));
        assert!(x.is_attribute());
        assert!(x.targets.is_none());
    }

    #[test]
    fn emit_variant_branch_metadata_and_properties() {
        let src = "\
#usda 1.0
def \"A\" (
    variantSets = \"v\"
)
{
    variantSet \"v\" = {
        \"one\" (
            kind = \"group\"
        ) {
            uniform token mode = \"fast\" (
                doc = \"branch doc\"
            )
            reorder properties = [\"mode\"]
            reorder nameChildren = [\"C\", \"B\"]
        }
    }
}
";
        let (result, tokens, paths) = emit_source(src);
        let spec = prim(&result, &tokens, &paths, "/A");
        let branch = &spec.variant_sets()[&tokens.intern("v")].variants[&tokens.intern("one")];
        // The branch's prim spec keeps its child order, as OpenUSD's does.
        assert_eq!(
            branch.prim_order,
            Some(vec![tokens.intern("C"), tokens.intern("B")])
        );
        let group = tokens.intern("group");
        assert_eq!(
            entries::field(&branch.fields, tokens.intern("kind")),
            Some(&FieldValue::Value(Value::Token(group)))
        );
        let mode = prop(&branch.properties, &tokens.intern("mode"));
        assert_eq!(mode.variability, Variability::Uniform);
        assert!(mode.metadata(tokens.intern("documentation")).is_some());
        assert_eq!(branch.property_order, Some(vec![tokens.intern("mode")]));
    }

    #[test]
    fn emit_path_expression_is_typed() {
        let src = "#usda 1.0\ndef \"A\" {\n    pathExpression e = \"/A/B //C\"\n    pathExpression[] l = [\"/X\"]\n}\n";
        let (result, tokens, paths) = emit_source(src);
        let spec = prim(&result, &tokens, &paths, "/A");
        assert_eq!(
            attr_default(&spec.properties, &tokens.intern("e")),
            Some(&Value::PathExpression(Arc::from("/A/B //C")))
        );
        assert_eq!(
            attr_default(&spec.properties, &tokens.intern("l")),
            Some(&Value::Array(vec![Value::PathExpression(Arc::from("/X"))]))
        );
    }

    #[test]
    fn prim_paths_intern_as_their_parsed_paths_do() {
        // The same tokens and paths, in the same order, as interning the
        // parsed `Path`, including for text that does not parse.
        let (tokens, paths) = (TokenInterner::default(), PathInterner::default());
        let (parsed_tokens, parsed_paths) = (TokenInterner::default(), PathInterner::default());
        let mut resolver = StubResolver::new();
        let ctx = EmitCtx {
            registry: None,
            arrays: crate::usda::read::PreparedValues::default(),
            targets: ParsedTargets::default(),
            tokens: &tokens,
            paths: &paths,
            resolver: &mut resolver,
            defer_variant_arcs: false,
            layer_id: LayerId(1),
            resolved_layers: Vec::new(),
            diagnostics: Vec::new(),
            rejections: Vec::new(),
            rejected: false,
            emitted_arcs: false,
            property_types: Vec::new(),
        };
        for text in [
            "/", "/A/B/C", "/A", "/A/B", "/A//B", "/A/X/", "//Y", "Z", "", "/A.b", "/D/E/F/G",
        ] {
            let parsed = Path::parse_absolute(text, &parsed_tokens)
                .ok()
                .map(|path| parsed_paths.intern(path));
            assert_eq!(ctx.intern_prim_path(text), parsed, "{text}");
            assert_eq!(
                tokens.intern("probe"),
                parsed_tokens.intern("probe"),
                "{text}"
            );
            let probe = |paths: &PathInterner, tokens: &TokenInterner| {
                paths.intern(Path::parse_absolute("/probe", tokens).expect("a path"))
            };
            assert_eq!(probe(&paths, &tokens), probe(&parsed_paths, &parsed_tokens));
        }
    }

    #[test]
    fn absolute_path_anchors_relative_paths() {
        assert_eq!(absolute_path("/A/B", "/X"), "/A/B");
        assert_eq!(absolute_path("../Sym", "/Root/Rig/Left"), "/Root/Rig/Sym");
        assert_eq!(absolute_path("Child", "/Root/Left"), "/Root/Left/Child");
        assert_eq!(absolute_path(".weight", "/Root/Left"), "/Root/Left.weight");
        assert_eq!(absolute_path("../B.attr", "/A/C"), "/A/B.attr");
        assert_eq!(absolute_path("../..", "/A/B"), "/");
        assert_eq!(absolute_path("./C", "/A"), "/A/C");
    }

    /// A resolver that defers arcs inside variant branches and records
    /// the asset paths it resolves.
    #[derive(Default)]
    struct DeferringResolver {
        resolved: Vec<String>,
    }

    impl AssetResolver for DeferringResolver {
        fn resolve(
            &mut self,
            asset_path: &str,
            _anchor: Option<LayerId>,
            _tokens: &TokenInterner,
            _paths: &PathInterner,
        ) -> Result<ResolvedAsset, AssetResolveError> {
            self.resolved.push(asset_path.into());
            let id = LayerId(100 + self.resolved.len() as u64);
            Ok(ResolvedAsset {
                layer_id: id,
                resolved_path: Arc::from(asset_path),
                layer: Some(Layer::new(id)),
            })
        }

        fn resolved_path(&self, _id: LayerId) -> Option<&str> {
            None
        }

        fn defers_variant_arcs(&self) -> bool {
            true
        }
    }

    /// A resolver that cannot supply any asset yet.
    struct UnavailableResolver;

    impl AssetResolver for UnavailableResolver {
        fn resolve(
            &mut self,
            _asset_path: &str,
            _anchor: Option<LayerId>,
            _tokens: &TokenInterner,
            _paths: &PathInterner,
        ) -> Result<ResolvedAsset, AssetResolveError> {
            Err(AssetResolveError::Unavailable)
        }

        fn resolved_path(&self, _id: LayerId) -> Option<&str> {
            None
        }
    }

    /// An arc whose asset the resolver cannot supply yet stays deferred,
    /// anchored to the layer, for composition to ask for again; a sublayer
    /// keeps its asset path with no layer, which composition resolves
    /// through the store; an asset that is not found stays unresolved.
    #[test]
    fn unavailable_assets_keep_their_arcs_deferred() {
        let src = "#usda 1.0\n(subLayers = [@sub.usda@])\ndef \"P\" (prepend references = @later.usda@) {}\n";
        let cst = parse_cst(src);
        let ast = crate::usda::lower::lower(&cst.tree, src);
        let tokens = TokenInterner::default();
        let paths = PathInterner::default();
        let result = emit(
            &ast.layer,
            LayerId(1),
            &tokens,
            &paths,
            &mut UnavailableResolver,
        );
        assert_eq!(
            result.layer.sublayers(),
            [SublayerEntry::unresolved("sub.usda", LayerOffset::IDENTITY)]
        );
        let p = paths
            .lookup(&Path::parse_absolute("/P", &tokens).unwrap())
            .unwrap();
        let arc = &result.layer.prim(p).unwrap().references.prepend[0];
        assert!(arc.is_unresolved());
        assert_eq!(
            arc.source(),
            ReferenceSource::Asset {
                anchor: LayerId(1),
                path: "later.usda"
            }
        );
    }

    /// Arcs inside variant branches the layer selects itself, at every
    /// enclosing set, resolve; the rest are deferred to composition.
    ///
    /// Spec: AOUSD Core §10.3.2.5 (only the selected variant contributes).
    #[test]
    fn deferring_resolvers_resolve_only_locally_selected_branch_arcs() {
        let src = r#"#usda 1.0
def "P" (
    variants = { string a = "x" }
    prepend variantSets = "a"
    prepend references = @outside.usda@
) {
    variantSet "a" = {
        "x" (
            variants = { string b = "u" }
            prepend variantSets = "b"
            prepend references = @ax.usda@
        ) {
            variantSet "b" = {
                "u" (prepend references = @bu.usda@) {}
                "v" (prepend references = @bv.usda@) {}
            }
            def "C" (prepend references = @child.usda@) {}
        }
        "y" (prepend references = @ay.usda@) {
            def "C" (prepend references = @other.usda@) {}
        }
    }
}
"#;
        let cst = parse_cst(src);
        let ast = crate::usda::lower::lower(&cst.tree, src);
        let tokens = TokenInterner::default();
        let paths = PathInterner::default();
        let mut resolver = DeferringResolver::default();
        let result = emit(&ast.layer, LayerId(1), &tokens, &paths, &mut resolver);
        let mut resolved = resolver.resolved.clone();
        resolved.sort();
        assert_eq!(
            resolved,
            ["ax.usda", "bu.usda", "child.usda", "outside.usda"]
        );
        assert_eq!(result.resolved_layers.len(), 4);

        let p = paths
            .lookup(&Path::parse_absolute("/P", &tokens).unwrap())
            .unwrap();
        let (a, y) = (tokens.intern("a"), tokens.intern("y"));
        let spec = result.layer.prim(p).unwrap();
        let deferred = spec.variant_spec(&[(a, y)]).unwrap().references.prepend[0].clone();
        assert!(deferred.is_unresolved());
        assert_eq!(
            deferred.source(),
            ReferenceSource::Asset {
                anchor: LayerId(1),
                path: "ay.usda"
            }
        );
        let c = paths
            .lookup(&Path::parse_absolute("/P/C", &tokens).unwrap())
            .unwrap();
        let deferred_children: Vec<_> = result
            .layer
            .prim_specs(c)
            .flat_map(|spec| spec.references.prepend.iter())
            .filter_map(|arc| match arc.source() {
                ReferenceSource::Asset { path, .. } => Some(String::from(path)),
                _ => None,
            })
            .collect();
        assert_eq!(deferred_children, ["other.usda"]);
    }
