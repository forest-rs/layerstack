// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

    use super::*;
    use crate::usdc::section::{FieldDef, SpecDef};
    use crate::usdc::section::{PathTable, TokenTable};
    use crate::usdc::version::CrateVersion;
    use layerstack::AssetResolveError;

    use layerstack::NoAssets;

    /// Naming paths from the path tree assembles the layer naming them from
    /// their text does: prims in and out of variant branches, properties of
    /// each, a variant's own property, relationship targets and
    /// connections in every list op part, and children listed by name; and
    /// both assemble the layer that was written.
    #[test]
    fn the_path_tree_names_what_the_text_does() {
        let source = r#"#usda 1.0
def "World" {
    def "A" (
        variants = { string look = "x" }
        prepend variantSets = "look"
    ) {
        int count = 1
        rel target = </World/B.size>
        prepend rel others = [</World/A/Child>, </Other>]
        delete rel others = </World/B>
        double linked.connect = </World/B.size>
        variantSet "look" = {
            "x" {
                double shade = 0.5
                def "Inner" { double d = 2; }
            }
            "y" { }
        }
        def "Child" { custom token kind = "leaf"; }
    }
    over "B" { double size = 3; }
}
def "Other" {}
"#;
        let (tokens, paths) = (TokenInterner::default(), PathInterner::default());
        let read = crate::usda::read_usda(source, LayerId(1), &tokens, &paths, &mut NoAssets);
        assert!(
            read.parse_diagnostics.is_empty(),
            "{:?}",
            read.parse_diagnostics
        );
        let bytes = crate::usdc::save_usdc(&read.emitted.layer, &tokens, &paths).unwrap();
        let header = crate::usdc::header::parse_header(&bytes).unwrap();
        let toc = crate::usdc::toc::parse_toc(&bytes, header.toc_offset).unwrap();
        let mut budget = DecodeBudget::with_limit(u64::MAX);
        let sections =
            crate::usdc::section::parse_sections(&bytes, &toc, header.crate_version(), &mut budget)
                .unwrap();
        assert!(sections.paths.has_tree());
        let assemble_from = |sections: &CrateSections| {
            let mut budget = DecodeBudget::with_limit(u64::MAX);
            assemble(
                &bytes,
                sections,
                LayerId(1),
                &tokens,
                &paths,
                &mut NoAssets,
                &mut budget,
                &Threads::new(1),
            )
            .unwrap()
        };
        let tree = assemble_from(&sections);
        let mut text = sections.clone();
        text.paths = PathTable::from_texts(sections.path_texts());
        let text = assemble_from(&text);
        assert!(tree.layer == text.layer, "the same layer");
        assert_eq!(tree.diagnostics, text.diagnostics);
        assert!(tree.layer == read.emitted.layer, "the layer written");
    }

    /// An empty, non-explicit inheritPaths list op is still an authored field
    /// (AOUSD Core §7.6.2.3.3). Reusing its fieldset must preserve that fact.
    #[test]
    fn shared_prim_fieldset_preserves_authored_empty_inherits() {
        use crate::usdc::writer::{
            ListOp as CrateOp, Spec, SpecForm as Form, Value as V, write_crate,
        };
        let child = |path| {
            Spec::new(path, Form::Prim)
                .with_field("specifier", V::Specifier(Specifier::Def))
                .with_field(
                    "inheritPaths",
                    V::PathListOp(CrateOp::prepend(alloc::vec![])),
                )
        };
        let bytes = write_crate(&[
            Spec::new("/", Form::PseudoRoot).with_field(
                "primChildren",
                V::TokenVector(alloc::vec!["A".into(), "B".into()]),
            ),
            child("/A"),
            child("/B"),
        ])
        .unwrap();
        let store = layerstack::InMemoryStore::default();
        let read = crate::usdc::read_usdc(
            &bytes,
            LayerId(1),
            store.tokens(),
            store.paths(),
            &mut NoAssets,
        )
        .unwrap();
        assert!(read.diagnostics.is_empty(), "{:?}", read.diagnostics);
        for name in ["/A", "/B"] {
            let prim = read.layer.prim(store.path(name)).unwrap();
            assert!(
                prim.rare().unwrap().inherits.is_authored(),
                "{name} lost its inheritPaths field"
            );
        }
    }

    /// An `SdfUnregisteredValue` holding text is the USDA text of the
    /// metadata value, as OpenUSD's text parser recorded it: it reads as
    /// that USDA, not as a string of it, on the layer and on a prim; one
    /// holding a dictionary is the dictionary.
    ///
    /// Spec: AOUSD Core §7.4 (metadata fields).
    #[test]
    fn unregistered_metadata_reads_as_its_usda_text() {
        use crate::usdc::writer::{Spec, SpecForm as Form, Value as V, write_crate};
        let text = |text: &str| V::UnregisteredValue(Box::new(V::String(text.into())));
        let bytes = write_crate(&[
            Spec::new("/", Form::PseudoRoot)
                .with_field("primChildren", V::TokenVector(alloc::vec!["A".into()]))
                .with_field("label", text("\"1\""))
                .with_field("scale", text("1.5")),
            Spec::new("/A", Form::Prim)
                .with_field("specifier", V::Specifier(Specifier::Def))
                .with_field("words", text("[\"a\", \"b\"]"))
                .with_field(
                    "info",
                    V::UnregisteredValue(Box::new(V::Dictionary(alloc::vec![(
                        "k".into(),
                        V::Int(1)
                    )]))),
                ),
        ])
        .unwrap();
        let (tokens, paths) = (TokenInterner::default(), PathInterner::default());
        let read =
            crate::usdc::read_usdc(&bytes, LayerId(1), &tokens, &paths, &mut NoAssets).unwrap();
        assert!(read.diagnostics.is_empty(), "{:?}", read.diagnostics);
        let layer = &read.layer;
        let value = |value: Value| Some(FieldValue::Value(value));
        assert_eq!(
            layer.metadata(tokens.intern("label")).cloned(),
            value(Value::String("1".into()))
        );
        assert_eq!(
            layer.metadata(tokens.intern("scale")).cloned(),
            value(Value::Double(1.5))
        );
        let a = paths.intern(Path::parse_absolute("/A", &tokens).unwrap());
        let prim = layer.prims().get(&a).unwrap();
        let field = |name: &str| {
            let name = tokens.intern(name);
            prim.fields
                .iter()
                .find(|f| f.name == name)
                .map(|f| f.value.clone())
        };
        let words = alloc::vec![Value::String("a".into()), Value::String("b".into())];
        assert_eq!(field("words"), value(Value::array(words)));
        assert_eq!(
            field("info"),
            value(Value::Dictionary(alloc::vec![(
                "k".into(),
                Value::Int(1).into()
            )]))
        );
    }

    /// A time sample stored as an `SdfUnregisteredValue`, as OpenUSD's text
    /// parser records a sample of a type no type registers, reads as the
    /// text it is, as a default does; it read as a string, which the USDA
    /// writer refuses for such a type. OpenUSD 26.11 reads the sample of
    /// `widget g.timeSamples = { 1: 200 }` from its own crate file as
    /// `Sdf.UnregisteredValue('200')`.
    #[test]
    fn unregistered_time_samples_read_as_text() {
        use crate::usdc::writer::{Spec, SpecForm as Form, Value as V, write_crate};
        let text = |text: &str| V::UnregisteredValue(Box::new(V::String(text.into())));
        let bytes = write_crate(&[
            Spec::new("/", Form::PseudoRoot)
                .with_field("primChildren", V::TokenVector(alloc::vec!["P".into()])),
            Spec::new("/P", Form::Prim)
                .with_field("specifier", V::Specifier(Specifier::Def))
                .with_field("propertyChildren", V::TokenVector(alloc::vec!["g".into()])),
            Spec::new("/P.g", Form::Attribute)
                .with_field("typeName", V::Token("widget".into()))
                .with_field("custom", V::Bool(false))
                .with_field(
                    "timeSamples",
                    V::TimeSamples(alloc::vec![(1.0, text("200")), (2.0, text("alpha"))]),
                ),
        ])
        .unwrap();
        let (tokens, paths) = (TokenInterner::default(), PathInterner::default());
        let read =
            crate::usdc::read_usdc(&bytes, LayerId(1), &tokens, &paths, &mut NoAssets).unwrap();
        let p = paths.intern(Path::parse_absolute("/P", &tokens).unwrap());
        let prim = read.layer.prims().get(&p).unwrap();
        let g = tokens.intern("g");
        let attribute = prim
            .properties
            .iter()
            .find(|entry| entry.name == g)
            .expect("/P.g");
        assert_eq!(
            attribute.spec.time_samples.get().unwrap(),
            [
                (1.0, Value::Unregistered("200".into())),
                (2.0, Value::Unregistered("alpha".into()))
            ]
        );
    }

    /// Text values convert from the token table's text: strings, tokens,
    /// asset paths and path expressions, as attribute defaults, prim
    /// `typeName`s and metadata, and in a dictionary, through the generic
    /// decoder. Attributes declaring one `typeName` share its type, except
    /// where an array value makes it an array.
    #[test]
    fn text_values_convert_from_the_token_table() {
        use crate::usdc::writer::{Spec, SpecForm as Form, Value as V, write_crate};
        let attribute = |path: &str, type_name: &str, value: V| {
            Spec::new(path, Form::Attribute)
                .with_field("typeName", V::Token(type_name.into()))
                .with_field("default", value)
        };
        let bytes = write_crate(&[
            Spec::new("/", Form::PseudoRoot)
                .with_field("primChildren", V::TokenVector(alloc::vec!["A".into()]))
                .with_field("defaultPrim", V::Token("A".into())),
            Spec::new("/A", Form::Prim)
                .with_field("specifier", V::Specifier(Specifier::Def))
                .with_field("typeName", V::Token("Scope".into()))
                .with_field("kind", V::Token("component".into()))
                .with_field("documentation", V::String("a note".into())),
            attribute("/A.s", "string", V::String("hello".into())),
            attribute("/A.t", "token", V::Token("there".into())),
            attribute("/A.u", "asset", V::Asset("./u.usda".into())),
            attribute("/A.e", "pathExpression", V::PathExpression("/A/*".into())),
            attribute("/A.one", "int", V::Int(1)),
            attribute("/A.many", "int", V::IntArray(alloc::vec![1, 2])),
            Spec::new("/A.d", Form::Attribute)
                .with_field("typeName", V::Token("int".into()))
                .with_field(
                    "customData",
                    V::Dictionary(alloc::vec![("k".into(), V::String("v".into()))]),
                ),
        ])
        .unwrap();
        let (tokens, paths) = (TokenInterner::default(), PathInterner::default());
        let read =
            crate::usdc::read_usdc(&bytes, LayerId(1), &tokens, &paths, &mut NoAssets).unwrap();
        assert!(read.diagnostics.is_empty(), "{:?}", read.diagnostics);
        let layer = &read.layer;
        assert_eq!(layer.default_prim(), Some(tokens.intern("A")));
        let a = paths.intern(Path::parse_absolute("/A", &tokens).unwrap());
        let prim = layer.prims().get(&a).unwrap();
        assert_eq!(prim.type_name, Some(tokens.intern("Scope")));
        let field = |name: &str| {
            let name = tokens.intern(name);
            prim.fields
                .iter()
                .find(|f| f.name == name)
                .map(|f| f.value.clone())
        };
        assert_eq!(
            field("kind"),
            Some(FieldValue::Value(Value::Token(tokens.intern("component"))))
        );
        assert_eq!(
            field("documentation"),
            Some(FieldValue::Value(Value::String("a note".into())))
        );
        let property = |name: &str| {
            let name = tokens.intern(name);
            let entry = prim.properties.iter().find(|e| e.name == name).unwrap();
            Arc::clone(&entry.spec)
        };
        let default = |name: &str| property(name).default.clone().unwrap();
        assert_eq!(default("s"), Value::String("hello".into()));
        assert_eq!(default("t"), Value::Token(tokens.intern("there")));
        assert_eq!(default("u"), Value::Asset("./u.usda".into()));
        assert_eq!(default("e"), Value::PathExpression("/A/*".into()));
        let type_name =
            |name: &str| String::from(property(name).type_name.as_ref().unwrap().type_name());
        assert_eq!(type_name("s"), "string");
        assert_eq!(type_name("one"), "int");
        assert_eq!(type_name("many"), "int[]");
        assert_eq!(type_name("d"), "int");
        let custom = tokens.intern("customData");
        let data = property("d");
        let data = data.metadata.iter().find(|f| f.name == custom).unwrap();
        assert_eq!(
            data.value,
            FieldValue::Value(Value::Dictionary(alloc::vec![(
                "k".into(),
                Value::String("v".into()).into()
            )]))
        );
    }

    /// A resolver that resolves nothing and records what it is asked.
    #[derive(Default)]
    struct Recording(Vec<String>);

    impl AssetResolver for Recording {
        fn resolve(
            &mut self,
            asset: &str,
            _: Option<LayerId>,
            _: &TokenInterner,
            _: &PathInterner,
        ) -> Result<ResolvedAsset, AssetResolveError> {
            self.0.push(String::from(asset));
            Err(AssetResolveError::NotFound)
        }

        fn resolved_path(&self, _: LayerId) -> Option<&str> {
            None
        }
    }

    /// A resolver that cannot supply any asset yet.
    struct Unavailable;

    impl AssetResolver for Unavailable {
        fn resolve(
            &mut self,
            _: &str,
            _: Option<LayerId>,
            _: &TokenInterner,
            _: &PathInterner,
        ) -> Result<ResolvedAsset, AssetResolveError> {
            Err(AssetResolveError::Unavailable)
        }

        fn resolved_path(&self, _: LayerId) -> Option<&str> {
            None
        }
    }

    /// An arc whose asset the resolver cannot supply yet stays deferred,
    /// anchored to the layer, for composition to ask for again.
    #[test]
    fn unavailable_assets_keep_their_arcs_deferred() {
        let bytes = chunked_file(8);
        let (tokens, paths) = (TokenInterner::default(), PathInterner::default());
        let read =
            crate::usdc::read_usdc(&bytes, LayerId(1), &tokens, &paths, &mut Unavailable).unwrap();
        let p3 = paths
            .lookup(&Path::parse_absolute("/P3", &tokens).unwrap())
            .unwrap();
        let arc = &read.layer.prim(p3).unwrap().references.prepend[0];
        assert!(arc.is_unresolved());
        assert_eq!(
            arc.source(),
            ReferenceSource::Asset {
                anchor: LayerId(1),
                path: "./asset_3.usda"
            }
        );
    }

    /// A file of `n` prims and their properties, with what a read reports
    /// or resolves spread among them: prims sharing fieldsets, references
    /// and payloads the resolver is asked for, prim relocates, which are
    /// reported, and a variant set.
    fn chunked_file(n: usize) -> Vec<u8> {
        use crate::usdc::writer::{
            ListOp as Op, Reference as Arc_, Spec, SpecForm as Form, Value as V, write_crate,
        };
        let arc = |asset: &str| Arc_ {
            custom_data: Vec::new(),
            asset_path: String::from(asset),
            prim_path: String::new(),
            offset: 0.0,
            scale: 1.0,
        };
        let names: Vec<String> = (0..n).map(|i| alloc::format!("P{i}")).collect();
        let mut specs = alloc::vec![
            Spec::new("/", Form::PseudoRoot)
                .with_field("primChildren", V::TokenVector(names.clone()))
        ];
        for (i, name) in names.iter().enumerate() {
            let path = alloc::format!("/{name}");
            let mut prim = Spec::new(&path, Form::Prim)
                .with_field("specifier", V::Specifier(Specifier::Def))
                .with_field("typeName", V::Token("Scope".into()));
            if i % 7 == 3 {
                let asset = alloc::format!("./asset_{i}.usda");
                prim = prim.with_field(
                    "references",
                    V::ReferenceListOp(Op::prepend(alloc::vec![arc(&asset)])),
                );
            }
            if i % 11 == 5 {
                let asset = alloc::format!("./payload_{i}.usda");
                prim = prim.with_field(
                    "payload",
                    V::PayloadListOp(Op::prepend(alloc::vec![arc(&asset)])),
                );
            }
            if i % 13 == 9 {
                prim = prim.with_field(
                    "relocates",
                    V::Relocates(alloc::vec![("/a".into(), "/b".into())]),
                );
            }
            if i == n / 2 {
                prim = prim.with_field(
                    "variantSetNames",
                    V::StringListOp(Op::prepend(alloc::vec!["look".into()])),
                );
            }
            specs.push(prim);
            specs.push(
                Spec::new(alloc::format!("{path}.x"), Form::Attribute)
                    .with_field("typeName", V::Token("int".into()))
                    .with_field("default", V::Int(i32::try_from(i % 3).unwrap())),
            );
            specs.push(
                Spec::new(alloc::format!("{path}.label"), Form::Attribute)
                    .with_field("typeName", V::Token("string".into()))
                    .with_field("default", V::String(alloc::format!("label {i}"))),
            );
            specs.push(
                Spec::new(alloc::format!("{path}.next"), Form::Relationship).with_field(
                    "targetPaths",
                    V::PathListOp(Op::explicit(alloc::vec![alloc::format!(
                        "/P{}",
                        (i + 1) % n
                    )])),
                ),
            );
        }
        let host = alloc::format!("/P{}", n / 2);
        specs.push(Spec::new(
            alloc::format!("{host}{{look=}}"),
            Form::VariantSet,
        ));
        specs.push(Spec::new(
            alloc::format!("{host}{{look=red}}"),
            Form::Variant,
        ));
        write_crate(&specs).unwrap()
    }

    /// Assembling in chunks, on any number of threads, reads the layer a
    /// single pass does: the same specs, diagnostics in the same order, the
    /// resolver asked the same things in the same order, the same budget
    /// charged, and with too small a budget, the same error.
    #[test]
    #[cfg_attr(target_os = "wasi", ignore = "WASI runs tests without threads")]
    fn chunks_on_any_number_of_threads_read_what_one_pass_does() {
        let bytes = chunked_file(60);
        let header = crate::usdc::header::parse_header(&bytes).unwrap();
        let toc = crate::usdc::toc::parse_toc(&bytes, header.toc_offset).unwrap();
        let mut budget = DecodeBudget::with_limit(u64::MAX);
        let sections =
            crate::usdc::section::parse_sections(&bytes, &toc, header.crate_version(), &mut budget)
                .unwrap();
        // Shared interners: each read finds the ids the first interned.
        let (tokens, paths) = (TokenInterner::default(), PathInterner::default());
        let read = |limit: u64, threads: usize, chunk: usize| {
            let mut resolver = Recording::default();
            let mut budget = DecodeBudget::with_limit(limit);
            let result = assemble_in_chunks(
                &bytes,
                &sections,
                LayerId(1),
                &tokens,
                &paths,
                &mut resolver,
                &mut budget,
                &Threads::new(threads),
                chunk,
            );
            (result, resolver.0, budget.used())
        };
        let (whole, asked, used) = read(u64::MAX, 1, usize::MAX);
        let whole = whole.unwrap();
        assert!(!whole.diagnostics.is_empty());
        assert!(!asked.is_empty());
        for threads in [1, 2, 4] {
            for chunk in [1, 2, 3, 7, 64] {
                let (chunked, chunked_asked, chunked_used) = read(u64::MAX, threads, chunk);
                let chunked = chunked.unwrap();
                assert!(chunked.layer == whole.layer, "{threads} threads, {chunk}");
                assert_eq!(chunked.diagnostics, whole.diagnostics, "{threads} {chunk}");
                assert_eq!(chunked_asked, asked, "{threads} {chunk}");
                assert_eq!(chunked_used, used, "{threads} {chunk}");
            }
        }
        for limit in [used - 1, used / 2, used / 5] {
            let (expected, ..) = read(limit, 1, usize::MAX);
            let expected = expected.unwrap_err();
            for (threads, chunk) in [(1, 3), (4, 3), (4, 1)] {
                let (chunked, ..) = read(limit, threads, chunk);
                assert_eq!(chunked.unwrap_err(), expected, "{limit} {threads} {chunk}");
            }
        }
    }

    /// A file with no reference or payload field reads as a layer known
    /// to author none; one with either, in a variant branch or not, does
    /// not, and neither does the layer once it is edited.
    #[test]
    fn a_layer_without_arc_fields_is_noted_as_authoring_none() {
        let read = |source: &str| {
            let (tokens, paths) = (TokenInterner::default(), PathInterner::default());
            let text = crate::usda::read_usda(source, LayerId(1), &tokens, &paths, &mut NoAssets);
            let bytes = crate::usdc::save_usdc(&text.emitted.layer, &tokens, &paths).unwrap();
            let read =
                crate::usdc::read_usdc(&bytes, LayerId(1), &tokens, &paths, &mut NoAssets).unwrap();
            (read.layer, paths, tokens)
        };
        let (mut layer, paths, tokens) =
            read("#usda 1.0\ndef \"A\" {\n    int x = 1\n    def \"B\" {}\n}\n");
        assert!(layer.known_without_reference_arcs());
        let a = paths.intern(Path::parse_absolute("/A", &tokens).unwrap());
        layer.prim_mut(a).unwrap();
        assert!(
            !layer.known_without_reference_arcs(),
            "an edit ends the note"
        );
        for source in [
            "#usda 1.0\ndef \"A\" (references = </B>) {}\ndef \"B\" {}\n",
            "#usda 1.0\ndef \"A\" (payload = </B>) {}\ndef \"B\" {}\n",
            "#usda 1.0\ndef \"A\" (variantSets = \"v\") {\n    variantSet \"v\" = {\n        \"x\" (references = </B>) {}\n    }\n}\ndef \"B\" {}\n",
        ] {
            assert!(!read(source).0.known_without_reference_arcs(), "{source}");
        }
    }

    /// A property's prim path text is checked as parsing it would check it.
    #[test]
    fn property_owners_are_checked_as_parsed() {
        let tokens = TokenInterner::default();
        for text in [
            "/", "", "A", "/A", "/A/B", "/A//B", "/A/", "//A", "/A.b", "/A}", "/A:b", "/A/B C",
        ] {
            let parsed = !text.contains(['.', '}'])
                && text != "/"
                && Path::parse_absolute(text, &tokens).is_ok();
            assert_eq!(is_property_owner(text), parsed, "{text:?}");
        }
    }

    /// Specs sharing a fieldset are built once: prims are copies of one
    /// spec, properties share one, and each is what reading it alone
    /// gives; editing one leaves the others as they are.
    #[test]
    fn specs_sharing_a_fieldset_read_as_if_alone() {
        let source = r#"#usda 1.0
def Xform "A" (kind = "component") {
    rel r = </T>
    uniform token u = "x"
}
def Xform "B" (kind = "component") {
    rel r = </T>
    uniform token u = "x"
}
def "T" {}
"#;
        let (tokens, paths) = (TokenInterner::default(), PathInterner::default());
        let read = crate::usda::read_usda(source, LayerId(1), &tokens, &paths, &mut NoAssets);
        let bytes = crate::usdc::save_usdc(&read.emitted.layer, &tokens, &paths).unwrap();
        let header = crate::usdc::header::parse_header(&bytes).unwrap();
        let toc = crate::usdc::toc::parse_toc(&bytes, header.toc_offset).unwrap();
        let mut budget = DecodeBudget::with_limit(u64::MAX);
        let sections =
            crate::usdc::section::parse_sections(&bytes, &toc, header.crate_version(), &mut budget)
                .unwrap();
        let fieldset = |path: &str| {
            let spec = sections
                .specs
                .iter()
                .find(|spec| sections.path(spec.path_index as usize) == Some(path));
            spec.unwrap().fieldset_index
        };
        assert_eq!(fieldset("/A"), fieldset("/B"), "the prims share a fieldset");
        assert_eq!(fieldset("/A.r"), fieldset("/B.r"), "the relationships do");
        let mut budget = DecodeBudget::with_limit(u64::MAX);
        let assembled = assemble(
            &bytes,
            &sections,
            LayerId(1),
            &tokens,
            &paths,
            &mut NoAssets,
            &mut budget,
            &Threads::new(1),
        )
        .unwrap();
        assert!(
            assembled.diagnostics.is_empty(),
            "{:?}",
            assembled.diagnostics
        );
        let mut layer = assembled.layer;
        assert!(layer == read.emitted.layer, "the layer written");
        let [a, b] =
            ["/A", "/B"].map(|path| paths.intern(Path::parse_absolute(path, &tokens).unwrap()));
        let r = tokens.intern("r");
        let shared = |layer: &Layer| {
            let [a, b] = [a, b].map(|prim| {
                let spec = layer.prim(prim).unwrap();
                spec.properties
                    .iter()
                    .find(|entry| entry.name == r)
                    .unwrap()
                    .spec
                    .clone()
            });
            Arc::ptr_eq(&a, &b)
        };
        assert!(shared(&layer), "one relationship spec");
        let edited = layer.prim_mut(b).unwrap().property_mut(r).unwrap();
        edited.custom = true;
        assert!(!shared(&layer));
        assert!(
            !layer.prim(a).unwrap().property(r).unwrap().custom,
            "/A.r as read"
        );
    }

    /// Each spec sharing a fieldset reports what reading it reports, and
    /// is charged what reading it costs.
    #[test]
    fn specs_sharing_a_fieldset_each_report_and_are_charged() {
        let n = 3;
        let mut sections = shared_fieldset_sections(
            n,
            1,
            (0..n).map(|i| alloc::format!("/P{i}")).collect(),
            |i| i,
        );
        sections.tokens = [String::from("relocates")]
            .into_iter()
            .collect::<TokenTable>();
        let mut budget = DecodeBudget::with_limit(u64::MAX);
        let read = assemble_within(&sections, &mut budget).unwrap();
        let reported: Vec<&str> = read
            .diagnostics
            .iter()
            .map(|d| d.spec_path.as_str())
            .collect();
        assert_eq!(reported, ["/P0", "/P1", "/P2"]);

        // Every spec sharing the fieldset costs what the first did.
        let used = |specs: u32| {
            let paths = (0..specs).map(|i| alloc::format!("/P{i}")).collect();
            let sections = shared_fieldset_sections(specs, 64, paths, |i| i);
            let mut budget = DecodeBudget::with_limit(u64::MAX);
            assemble_within(&sections, &mut budget).unwrap();
            budget.used()
        };
        let (one, two, three) = (used(1), used(2), used(3));
        assert_eq!(three - two, two - one);
        assert!(two - one >= 64 / 16, "charged for the shared name");
    }

    /// Properties follow the authored `properties` order, those it does not
    /// name last in the order they came, whether the list is searched or
    /// hashed, and whether or not they came in order.
    #[test]
    fn properties_follow_their_authored_order() {
        let tokens = TokenInterner::default();
        let entry = |name: &str| PropertyEntry {
            name: tokens.intern(name),
            spec: Arc::new(PropertySpec::relationship()),
        };
        let names = |entries: &[PropertyEntry]| -> Vec<String> {
            entries
                .iter()
                .map(|entry| String::from(tokens.resolve(entry.name)))
                .collect()
        };
        for extra in [0, 20] {
            let mut children: Vec<TokenId> =
                ["c", "a", "b"].iter().map(|n| tokens.intern(n)).collect();
            // A long list names more properties than the prim has.
            children.extend((0..extra).map(|i| tokens.intern(alloc::format!("x{i}"))));
            let mut properties = alloc::vec![entry("a"), entry("z"), entry("b"), entry("c")];
            sort_by_children(&mut properties, &children);
            assert_eq!(names(&properties), ["c", "a", "b", "z"], "{extra}");
            sort_by_children(&mut properties, &children);
            assert_eq!(names(&properties), ["c", "a", "b", "z"], "in order already");
        }
    }

    #[test]
    fn identity_array_edits_retain_actual_kind_independently_of_declaration() {
        for byte in (1..=30).chain([56, 57]) {
            let kind = ValueType::try_from(byte).unwrap();
            let mut edit_rep = [0; 8];
            edit_rep[6] = byte;
            edit_rep[7] = 0x10; // identity edit, no payload or literals
            let mut declaration_rep = [0; 8];
            declaration_rep[0] = 2; // token index of "double[]"
            declaration_rep[6] = ValueType::Token as u8;
            declaration_rep[7] = 0x40;
            let sections = CrateSections {
                tokens: ["default", "typeName", "double[]"]
                    .into_iter()
                    .collect::<TokenTable>(),
                strings: Vec::new(),
                fields: alloc::vec![
                    FieldDef {
                        token_index: 0,
                        value_rep: edit_rep
                    },
                    FieldDef {
                        token_index: 1,
                        value_rep: declaration_rep
                    },
                ],
                fieldsets: alloc::vec![-1, 0, 1, -1],
                paths: PathTable::from_texts(["/A", "/A.a"]),
                specs: alloc::vec![
                    SpecDef {
                        path_index: 0,
                        fieldset_index: 0,
                        form: SpecForm::Prim
                    },
                    SpecDef {
                        path_index: 1,
                        fieldset_index: 1,
                        form: SpecForm::Attribute
                    },
                ],
                version: CrateVersion::NEWEST_READABLE,
            };
            let tokens = TokenInterner::default();
            let read = assemble(
                &[],
                &sections,
                LayerId(1),
                &tokens,
                &PathInterner::default(),
                &mut NoAssets,
                &mut DecodeBudget::with_limit(10_000),
                &Threads::new(1),
            )
            .unwrap();
            let property = &read.layer.prims().values().next().unwrap().properties[0].spec;
            assert_eq!(property.type_name.as_ref().unwrap().type_name(), "double[]");
            let value = property.default.as_ref().unwrap();
            assert!(value.array_edit_ref().unwrap().ops.is_empty());
            let actual = value.array_edit_type().unwrap();
            let element = array_edit_element_name(kind);
            assert_eq!(actual.type_name(), alloc::format!("{element}[]"));
            assert!(actual.is_array());
            assert_eq!(
                actual.default_scalar(),
                &layerstack::ValueType::from_name(element).unwrap().zero()
            );
        }
    }

    #[test]
    fn compact_integer_decode_preserves_width_and_signedness() {
        let values = [-1_i64, 0, 1, i64::MIN, i64::MAX];
        for (ty, expected) in [
            (
                ValueType::Bool,
                alloc::vec![
                    Value::Bool(true),
                    Value::Bool(false),
                    Value::Bool(true),
                    Value::Bool(false),
                    Value::Bool(true)
                ],
            ),
            (
                ValueType::UChar,
                alloc::vec![
                    Value::UChar(255),
                    Value::UChar(0),
                    Value::UChar(1),
                    Value::UChar(0),
                    Value::UChar(255)
                ],
            ),
            (
                ValueType::Int,
                alloc::vec![
                    Value::Int(-1),
                    Value::Int(0),
                    Value::Int(1),
                    Value::Int(0),
                    Value::Int(-1)
                ],
            ),
            (
                ValueType::UInt,
                alloc::vec![
                    Value::UInt(u32::MAX),
                    Value::UInt(0),
                    Value::UInt(1),
                    Value::UInt(0),
                    Value::UInt(u32::MAX)
                ],
            ),
            (
                ValueType::Int64,
                alloc::vec![
                    Value::Int64(-1),
                    Value::Int64(0),
                    Value::Int64(1),
                    Value::Int64(i64::MIN),
                    Value::Int64(i64::MAX)
                ],
            ),
            (
                ValueType::UInt64,
                alloc::vec![
                    Value::UInt64(u64::MAX),
                    Value::UInt64(0),
                    Value::UInt64(1),
                    Value::UInt64(1 << 63),
                    Value::UInt64((1 << 63) - 1)
                ],
            ),
        ] {
            let width = match ty {
                ValueType::Bool | ValueType::UChar => 1,
                ValueType::Int | ValueType::UInt => 4,
                _ => 8,
            };
            let mut data = alloc::vec![0; 8];
            data.extend_from_slice(&(values.len() as u64).to_le_bytes());
            for value in values {
                data.extend_from_slice(&value.to_le_bytes()[..width]);
            }
            let mut raw = [0; 8];
            raw[0] = 8;
            raw[6] = ty as u8;
            raw[7] = 0x80;
            let sections = CrateSections {
                tokens: TokenTable::default(),
                strings: Vec::new(),
                fields: Vec::new(),
                fieldsets: Vec::new(),
                paths: PathTable::default(),
                specs: Vec::new(),
                version: CrateVersion::NEWEST_READABLE,
            };
            let decoded = decode_field_within(
                &RawValueRep::new(raw),
                &data,
                &sections,
                &mut DecodeBudget::with_limit(100),
                None,
            )
            .unwrap();
            let DecodedField::Value(CrateValue::TypedArray(array)) = decoded else {
                panic!("native integer array")
            };
            assert_eq!(Value::TypedArray(array), Value::Array(expected));
        }
    }

    #[test]
    fn compact_array_fields_preserve_metadata_defaults_and_variants() {
        for tag in (1..=9).chain(13..=30).chain(core::iter::once(56)) {
            let ty = ValueType::try_from(tag).unwrap();
            let mut data = alloc::vec![0; 8];
            data.extend_from_slice(&1_u64.to_le_bytes());
            data.extend_from_slice(&[0x81; 128]);
            let mut raw = [0; 8];
            raw[0] = 8;
            raw[6] = tag;
            raw[7] = 0x80;
            let sections = CrateSections {
                tokens: ["default", "customArray"]
                    .into_iter()
                    .collect::<TokenTable>(),
                strings: Vec::new(),
                fields: alloc::vec![
                    FieldDef {
                        token_index: 0,
                        value_rep: raw
                    },
                    FieldDef {
                        token_index: 1,
                        value_rep: raw
                    },
                ],
                fieldsets: alloc::vec![0, -1, 1, -1],
                paths: PathTable::from_texts(["/P", "/P.a", "/P{v=x}", "/P{v=x}.a"]),
                specs: alloc::vec![
                    SpecDef {
                        path_index: 0,
                        fieldset_index: 2,
                        form: SpecForm::Prim
                    },
                    SpecDef {
                        path_index: 1,
                        fieldset_index: 0,
                        form: SpecForm::Attribute
                    },
                    SpecDef {
                        path_index: 2,
                        fieldset_index: 2,
                        form: SpecForm::Variant
                    },
                    SpecDef {
                        path_index: 3,
                        fieldset_index: 0,
                        form: SpecForm::Attribute
                    },
                ],
                version: CrateVersion::NEWEST_READABLE,
            };
            let tokens = TokenInterner::default();
            let paths = PathInterner::default();
            let result = assemble(
                &data,
                &sections,
                LayerId(1),
                &tokens,
                &paths,
                &mut NoAssets,
                &mut DecodeBudget::with_limit(100),
                &Threads::new(1),
            )
            .unwrap();
            assert!(result.diagnostics.is_empty());
            let prim = result.layer.prims().values().next().unwrap();
            let expected = if tag <= 6 {
                Value::Array(alloc::vec![match ty {
                    ValueType::Bool => Value::Bool(true),
                    ValueType::UChar => Value::UChar(0x81),
                    ValueType::Int => Value::Int(i32::from_le_bytes([0x81; 4])),
                    ValueType::UInt => Value::UInt(u32::from_le_bytes([0x81; 4])),
                    ValueType::Int64 => Value::Int64(i64::from_le_bytes([0x81; 8])),
                    ValueType::UInt64 => Value::UInt64(u64::from_le_bytes([0x81; 8])),
                    _ => unreachable!(),
                }])
            } else if matches!(tag, 7 | 8 | 9 | 56) {
                Value::Array(alloc::vec![match ty {
                    ValueType::Half => Value::Half(u16::from_le_bytes([0x81; 2])),
                    ValueType::Float => Value::Float(f32::from_le_bytes([0x81; 4])),
                    ValueType::Double => Value::Double(f64::from_le_bytes([0x81; 8])),
                    _ => Value::TimeCode(f64::from_le_bytes([0x81; 8])),
                }])
            } else {
                Value::Array(alloc::vec![convert_math_value(ty, &data[16..])])
            };
            let property = prim.property(tokens.intern("a")).unwrap();
            assert_eq!(property.default, Some(expected.clone()));
            assert!(property.type_name.as_ref().unwrap().is_array());
            assert_eq!(
                prim.field(tokens.intern("customArray")),
                Some(&FieldValue::Value(expected.clone()))
            );
            let variant = &prim.variant_sets()[&tokens.intern("v")].variants[&tokens.intern("x")];
            assert_eq!(variant.properties[0].spec.default, Some(expected.clone()));
            assert_eq!(variant.fields[0].value, FieldValue::Value(expected));
        }
    }

    #[test]
    fn unused_math_fields_are_still_validated() {
        let mut sections = shared_fieldset_sections(1, 1, alloc::vec!["/Missing.a".into()], |_| 0);
        let mut raw = [0; 8];
        raw[0] = 8;
        raw[6] = ValueType::Vec3f as u8;
        raw[7] = 0x80;
        sections.fields[0].value_rep = raw;
        for form in [
            SpecForm::Attribute,
            SpecForm::Relationship,
            SpecForm::Connection,
            SpecForm::VariantSet,
            SpecForm::Variant,
            SpecForm::Mapper,
        ] {
            sections.specs[0].form = form;
            assert!(matches!(
                assemble_within(&sections, &mut DecodeBudget::with_limit(100)),
                Err(UsdcError::UnexpectedEof { .. })
            ));
        }
    }

    /// Sections of `n` prim specs sharing one fieldset whose single field,
    /// an inlined int, is named with `name_len` bytes; spec `i` has path
    /// `path_of(i)`.
    fn shared_fieldset_sections(
        n: u32,
        name_len: usize,
        paths: Vec<String>,
        path_of: impl Fn(u32) -> u32,
    ) -> CrateSections {
        let mut rep = [0_u8; 8];
        rep[6] = ValueType::Int as u8;
        rep[7] = 0x40; // inlined
        CrateSections {
            tokens: ["x".repeat(name_len)].into_iter().collect::<TokenTable>(),
            strings: Vec::new(),
            fields: alloc::vec![FieldDef {
                token_index: 0,
                value_rep: rep,
            }],
            fieldsets: alloc::vec![0, -1],
            paths: PathTable::from_texts(paths),
            specs: (0..n)
                .map(|i| SpecDef {
                    path_index: path_of(i),
                    fieldset_index: 0,
                    form: SpecForm::Prim,
                })
                .collect(),
            version: CrateVersion::NEWEST_READABLE,
        }
    }

    fn assemble_within(
        sections: &CrateSections,
        budget: &mut DecodeBudget,
    ) -> Result<AssembleResult, UsdcError> {
        assemble(
            &[],
            sections,
            LayerId(1),
            &TokenInterner::default(),
            &PathInterner::default(),
            &mut NoAssets,
            budget,
            &Threads::new(1),
        )
    }

    /// The re-review's probe: specs sharing a fieldset share its long field
    /// name, and each use is charged by the name's length, so a budget that
    /// covers only the specs and their values fails.
    #[test]
    fn shared_field_names_are_charged_per_use() {
        let n = 128;
        let name_len = 4096;
        let sections = shared_fieldset_sections(
            n,
            name_len,
            (0..n).map(|i| alloc::format!("/P{i}")).collect(),
            |i| i,
        );

        let mut budget = DecodeBudget::with_limit(2 * u64::from(n));
        assert_eq!(
            assemble_within(&sections, &mut budget).err(),
            Some(UsdcError::DecodeBudgetExceeded {
                limit: 2 * u64::from(n)
            })
        );

        let mut budget = DecodeBudget::with_limit(u64::MAX);
        assemble_within(&sections, &mut budget).unwrap();
        let names = u64::from(n) * (name_len / 16) as u64;
        assert!(budget.used() >= names, "{} < {names}", budget.used());
    }

    /// Specs sharing one long path are charged for each use of it.
    #[test]
    fn shared_spec_paths_are_charged_per_use() {
        let n = 128;
        let path = alloc::format!("/{}", "P".repeat(4095));
        let sections = shared_fieldset_sections(n, 1, alloc::vec![path], |_| 0);
        let mut budget = DecodeBudget::with_limit(u64::MAX);
        assemble_within(&sections, &mut budget).unwrap();
        let paths = u64::from(n) * 4096 / 16;
        assert!(budget.used() >= paths, "{} < {paths}", budget.used());
    }

    #[test]
    fn validated_property_text_matches_interned_spelling() {
        // Borrowed keys must be identical to the previous display/resolve
        // keys, including namespace separators and text the parser permits.
        for text in [
            "/World/Mesh.primvars:st",
            "/World/Mesh.material:binding",
            "/世界/形状.displayColor",
            "/P[x].a[b]",
            "/P.a b",
        ] {
            let tokens = TokenInterner::default();
            let paths = PathInterner::default();
            let property = PropertyPath::parse(text, &tokens, &paths).unwrap();
            let (prim, name) = text.rsplit_once('.').unwrap();
            assert_eq!(prim, paths.display(property.prim_path(), &tokens));
            assert_eq!(name, tokens.resolve(property.property()));
        }
    }

    #[test]
    fn split_property_simple() {
        let tokens = TokenInterner::default();
        let paths = PathInterner::default();
        let property = PropertyPath::parse("/Cube.size", &tokens, &paths).unwrap();
        assert_eq!(paths.display(property.prim_path(), &tokens), "/Cube");
        assert_eq!(tokens.resolve(property.property()), "size");
    }

    #[test]
    fn split_property_nested() {
        let tokens = TokenInterner::default();
        let paths = PathInterner::default();
        let property = PropertyPath::parse("/World/Cube.visibility", &tokens, &paths).unwrap();
        assert_eq!(paths.display(property.prim_path(), &tokens), "/World/Cube");
        assert_eq!(tokens.resolve(property.property()), "visibility");
    }

    #[test]
    fn split_property_none() {
        let tokens = TokenInterner::default();
        let paths = PathInterner::default();
        assert!(PropertyPath::parse("/Cube", &tokens, &paths).is_err());
    }

    #[test]
    fn split_trailing_selections_ok() {
        assert_eq!(
            split_trailing_selections("/Prim{shadingVariant=}"),
            Some(("/Prim", alloc::vec![("shadingVariant", "")]))
        );
        assert_eq!(
            split_trailing_selections("/Prim{shadingVariant=red}"),
            Some(("/Prim", alloc::vec![("shadingVariant", "red")]))
        );
        // Nested in another branch of the same prim: each enclosing
        // selection is kept, outermost first.
        assert_eq!(
            split_trailing_selections("/Prim{set=red}{inner=}"),
            Some(("/Prim", alloc::vec![("set", "red"), ("inner", "")]))
        );
        assert_eq!(
            split_trailing_selections("/Prim{set=red}{inner=x}{set=red}"),
            Some((
                "/Prim",
                alloc::vec![("set", "red"), ("inner", "x"), ("set", "red")]
            ))
        );
        // On a prim inside a branch.
        assert_eq!(
            split_trailing_selections("/A/Prim{set=red}Child{inner=x}"),
            Some(("/A/Prim{set=red}Child", alloc::vec![("inner", "x")]))
        );
    }

    #[test]
    fn variant_paths_below_variant_children_are_not_a_variant() {
        // A child prim of a variant, its property, and paths naming no
        // prim.
        for path in [
            "/Prim{set=red}Child",
            "/Prim{set=red}Child.color",
            "/Prim{set=red}.color",
            "/Prim",
            "/{set=red}",
            "{set=red}",
            "/Prim{=red}",
        ] {
            assert_eq!(split_trailing_selections(path), None, "{path}");
        }
    }

    #[test]
    fn parent_prim_path_root_child() {
        assert_eq!(parent_prim_path("/Cube"), Some("/"));
    }

    #[test]
    fn parent_prim_path_nested() {
        assert_eq!(parent_prim_path("/World/Cube"), Some("/World"));
    }

    #[test]
    fn parent_prim_path_root() {
        assert!(parent_prim_path("/").is_none());
    }
