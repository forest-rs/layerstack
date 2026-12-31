// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

use alloc::string::ToString;
use alloc::vec;

use super::*;
use crate::usda::ast;
use crate::usda::parser::parse;

fn first_attribute(prim: &mut Prim) -> &mut Attribute {
    match &mut prim.properties[0] {
        Property::Attribute(attribute) => attribute,
        Property::Relationship(_) => unreachable!("the first property is an attribute"),
    }
}

fn mesh_doc() -> Document {
    let mut mesh = Prim::def("Mesh", "Tri");
    mesh.push_property(Attribute::new(
        "points",
        "point3f[]",
        Value::Float3Array(vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 0.1, -2.5e-3]].into()),
    ));
    mesh.push_property(Attribute::new(
        "faceVertexCounts",
        "int[]",
        Value::IntArray(vec![3].into()),
    ));
    mesh.push_property(
        Attribute::new(
            "primvars:st",
            "texCoord2f[]",
            Value::Float2Array(vec![[0.0, 0.0], [1.0, 0.0], [0.0, 1.0]].into()),
        )
        .with_metadata("interpolation", Value::Token("vertex".into())),
    );
    mesh.push_property(
        Attribute::new("subdivisionScheme", "token", Value::Token("none".into())).uniform(),
    );
    mesh.push_property(
        Attribute::new("exedra:label", "string", Value::String("say \"hi\"".into())).custom(),
    );
    let mut root = Prim::def("Xform", "Root");
    root.metadata
        .push(Metadatum::new("kind", Value::Token("component".into())));
    root.push_property(Attribute::new(
        "xformOp:transform",
        "matrix4d",
        Value::Matrix4d([
            [1.0, 0.0, 0.0, 0.0],
            [0.0, 1.0, 0.0, 0.0],
            [0.0, 0.0, 1.0, 0.0],
            [2.0, 3.0, 4.0, 1.0],
        ]),
    ));
    root.children.push(mesh);
    Document {
        default_prim: Some("Root".into()),
        metadata: vec![
            Metadatum::new("metersPerUnit", Value::Double(1.0)),
            Metadatum::new("upAxis", Value::Token("Z".into())),
        ],
        prims: vec![root],
        ..Document::new()
    }
}

#[test]
fn golden_text() {
    let text = mesh_doc().to_usda().unwrap();
    let expected = r#"#usda 1.0
(
    defaultPrim = "Root"
    metersPerUnit = 1
    upAxis = "Z"
)

def Xform "Root" (
    kind = "component"
)
{
    matrix4d xformOp:transform = ( (1, 0, 0, 0), (0, 1, 0, 0), (0, 0, 1, 0), (2, 3, 4, 1) )

    def Mesh "Tri"
    {
        custom string exedra:label = 'say "hi"'
        int[] faceVertexCounts = [3]
        point3f[] points = [(0, 0, 0), (1, 0, 0), (0, 0.1, -0.0025)]
        texCoord2f[] primvars:st = [(0, 0), (1, 0), (0, 1)] (
            interpolation = "vertex"
        )
        uniform token subdivisionScheme = "none"
    }
}

"#;
    assert_eq!(text, expected, "writer output");
    assert_eq!(text, mesh_doc().to_usda().unwrap(), "deterministic");
}

#[test]
fn output_reparses_with_authored_details() {
    let text = mesh_doc().to_usda().unwrap();
    let parsed = parse(&text);
    assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
    let layer = &parsed.layer;
    let meta: Vec<(&str, String)> = layer
        .metadata
        .iter()
        .filter_map(|m| match m {
            ast::LayerMeta::Custom(entry) => Some((entry.key, alloc::format!("{:?}", entry.value))),
            _ => None,
        })
        .collect();
    assert_eq!(meta.len(), 3, "layer metadata entries: {meta:?}");
    assert_eq!(meta[0].0, "defaultPrim", "first layer metadata key");
    assert_eq!(meta[2].0, "upAxis", "last layer metadata key");

    let root = &layer.prims[0];
    assert_eq!(root.type_name.as_deref(), Some("Xform"), "root type");
    let ast::PrimChild::Prim(mesh) = &root.children[1] else {
        panic!("expected child prim");
    };
    let attrs: Vec<&ast::Attribute<'_>> = mesh
        .children
        .iter()
        .filter_map(|c| match c {
            ast::PrimChild::Attribute(a) => Some(a),
            _ => None,
        })
        .collect();
    let st = attrs.iter().find(|a| a.name == "primvars:st").unwrap();
    assert_eq!(st.type_name, "texCoord2f", "st type");
    assert!(st.is_array, "st is an array");
    assert_eq!(st.metadata.len(), 1, "st metadata");
    assert_eq!(st.metadata[0].key, "interpolation", "st metadata key");
    let scheme = attrs
        .iter()
        .find(|a| a.name == "subdivisionScheme")
        .unwrap();
    assert!(
        scheme.uniform && !scheme.custom,
        "subdivisionScheme qualifiers"
    );
    let label = attrs.iter().find(|a| a.name == "exedra:label").unwrap();
    assert!(
        label.custom && !label.uniform,
        "custom attribute qualifiers"
    );
}

#[test]
fn wide_sibling_groups_report_the_first_invalid_spec_in_walk_order() {
    let group = || {
        (0..48)
            .map(|i| Prim::def("Scope", alloc::format!("P{i}")))
            .collect::<Vec<_>>()
    };
    let mut doc = Document::new();
    doc.prims = group();
    doc.prims[47].name = "P0".into();
    doc.prims[0].children = group();
    doc.prims[0].children[46].name = "P2".into();
    assert_eq!(
        doc.validate(),
        Err(WriteError::Duplicate {
            path: "/P0/P2".into()
        })
    );
    doc.prims[0].children[46].name = "P46".into();
    assert_eq!(
        doc.validate(),
        Err(WriteError::Duplicate { path: "/P0".into() })
    );
    doc.prims[47].name = "P47".into();
    let prim = &mut doc.prims[0];
    for i in 0..48 {
        prim.push_property(Attribute::new(alloc::format!("v{i}"), "int", Value::Int(i)));
    }
    prim.push_property(Relationship::new("v0", "/P1"));
    assert_eq!(
        doc.validate(),
        Err(WriteError::Duplicate {
            path: "/P0.v0".into()
        })
    );
}

#[test]
fn rejects_invalid_documents() {
    // `defaultPrim` is written as authored, whether or not the document
    // holds the prim: a root layer may name one its sublayers hold.
    for path in ["Root/Tri", "/Root/Tri", "/Root", "Missing", "Root/Missing"] {
        let mut doc = mesh_doc();
        doc.default_prim = Some(path.into());
        let text = doc.to_usda().expect("any defaultPrim writes");
        assert!(
            text.contains(&alloc::format!("defaultPrim = \"{path}\"")),
            "written as authored"
        );
    }

    let mut doc = mesh_doc();
    first_attribute(&mut doc.prims[0].children[0]).type_name = "normal3f".into();
    assert_eq!(
        doc.to_usda(),
        Err(WriteError::TypeMismatch {
            path: "/Root/Tri.points".into(),
            type_name: "normal3f".into()
        }),
        "array value needs an array type"
    );

    let mut doc = mesh_doc();
    first_attribute(&mut doc.prims[0].children[0]).type_name = "vec3f[]".into();
    assert!(
        matches!(doc.to_usda(), Err(WriteError::UnknownType { .. })),
        "unknown type"
    );

    let mut doc = mesh_doc();
    doc.prims[0].children[0].name = "1bad".into();
    assert!(
        matches!(doc.to_usda(), Err(WriteError::InvalidName { .. })),
        "prim names are identifiers"
    );

    let mut doc = mesh_doc();
    let dup = doc.prims[0].children[0].properties[0].clone();
    doc.prims[0].children[0].push_property(dup);
    assert_eq!(
        doc.to_usda(),
        Err(WriteError::Duplicate {
            path: "/Root/Tri.points".into()
        }),
        "duplicate attribute"
    );

    let mut doc = mesh_doc();
    doc.metadata
        .push(Metadatum::new("defaultPrim", Value::Token("Root".into())));
    assert!(
        matches!(doc.to_usda(), Err(WriteError::Duplicate { .. })),
        "defaultPrim cannot be repeated as generic metadata"
    );

    let mut doc = mesh_doc();
    doc.prims[0].children[0].push_property(Attribute::new(
        "tex",
        "asset",
        Value::Asset("a\nb.png".into()),
    ));
    assert!(
        matches!(doc.to_usda(), Err(WriteError::InvalidAssetPath { .. })),
        "unquotable asset path"
    );
    // OpenUSD's `SdfAssetPath` refuses control characters.
    for asset in ["a\x10b.png", "a\u{85}b.png"] {
        let mut doc = mesh_doc();
        doc.prims[0].children[0].push_property(Attribute::new(
            "tex",
            "asset[]",
            Value::AssetArray(vec![asset.into()]),
        ));
        assert!(
            matches!(doc.to_usda(), Err(WriteError::InvalidAssetPath { .. })),
            "{asset:?}"
        );
    }

    // An asset path holding `@` is written between `@@@`, escaping `@@@`.
    let mut doc = mesh_doc();
    for (name, asset) in [("one", "a@b.png"), ("three", "a@@@b.png")] {
        doc.prims[0].children[0].push_property(Attribute::new(
            name,
            "asset",
            Value::Asset(asset.into()),
        ));
    }
    let text = doc.to_usda().unwrap();
    assert!(text.contains("asset one = @@@a@b.png@@@"), "{text}");
    assert!(text.contains("asset three = @@@a\\@@@b.png@@@"), "{text}");
}

#[test]
fn scalar_spellings() {
    let mut prim = Prim::new(Specifier::Over, None, "P");
    prim.metadata.push(Metadatum::new(
        "customData",
        Value::Dictionary(vec![
            ("a:b".to_string(), Value::Int(1)),
            (
                "nested".to_string(),
                Value::Dictionary(vec![("s".to_string(), Value::String("x\\y".into()))]),
            ),
        ]),
    ));
    prim.push_property(Attribute::new(
        "f",
        "float[]",
        Value::FloatArray(vec![f32::INFINITY, f32::NEG_INFINITY, f32::NAN, 0.1, -0.0].into()),
    ));
    prim.push_property(Attribute::new(
        "tex",
        "asset",
        Value::Asset("textures/a.png".into()),
    ));
    let doc = Document {
        prims: vec![prim],
        ..Document::new()
    };
    let text = doc.to_usda().unwrap();
    let expected = r#"#usda 1.0

over "P" (
    customData = {
        int "a:b" = 1
        dictionary nested = {
            string s = "x\\y"
        }
    }
)
{
    float[] f = [inf, -inf, nan, 0.1, -0]
    asset tex = @textures/a.png@
}

"#;
    assert_eq!(text, expected, "scalar spellings");
    let parsed = parse(&text);
    assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
}

#[test]
fn quath_arrays_are_written_real_part_first() {
    // Bits stored `[i, j, k, r]`: a 90° turn about Z and the identity.
    let value = Value::QuathArray(vec![[0, 0, 0x39a8, 0x39a8], [0, 0, 0, 0x3c00]].into());
    let text = doc_with(Attribute::new("orientations", "quath[]", value.clone()))
        .to_usda()
        .unwrap();
    assert!(
        text.contains("quath[] orientations = [(0.707031, 0, 0, 0.707031), (1, 0, 0, 0)]"),
        "{text}"
    );
    assert!(parse(&text).diagnostics.is_empty(), "reparses");
    assert_eq!(value.canonical_type_name(), "quath[]", "canonical type");
    for wrong in ["half4[]", "float4[]", "quatf[]", "quath"] {
        let err = doc_with(Attribute::new("q", wrong, value.clone()))
            .to_usda()
            .unwrap_err();
        assert!(
            matches!(err, WriteError::TypeMismatch { .. }),
            "{wrong}: {err:?}"
        );
    }
}

fn doc_with(attribute: Attribute) -> Document {
    let mut prim = Prim::def("Xform", "Root");
    prim.push_property(attribute);
    Document {
        prims: vec![prim],
        ..Document::new()
    }
}

/// A list op in a dictionary is valid, as a crate file holds one, but
/// the text writer refuses it, naming the field and the key path.
#[test]
fn dictionary_list_ops_are_refused_as_text() {
    let nested = Value::Dictionary(vec![(
        "d".to_string(),
        Value::Dictionary(vec![(
            "x".to_string(),
            Value::IntListOp(ListOp::explicit(vec![1])),
        )]),
    )]);
    let mut prim = Prim::def("Xform", "Root");
    prim.metadata.push(Metadatum::new("customData", nested));
    let doc = Document {
        prims: vec![prim],
        ..Document::new()
    };
    assert_eq!(doc.validate(), Ok(()));
    assert_eq!(
        doc.to_usda(),
        Err(WriteError::DictionaryListOp {
            path: "/Root#customData".into(),
            key: "d/x".into(),
        })
    );
}

#[test]
fn dictionaries_are_metadata_not_attribute_types() {
    let dict = Value::Dictionary(vec![("k".to_string(), Value::Int(1))]);
    let with_default = Attribute::new("data", "dictionary", dict.clone()).custom();
    assert_eq!(
        doc_with(with_default).to_usda(),
        Err(WriteError::UnknownType {
            path: "/Root.data".into(),
            type_name: "dictionary".into()
        }),
        "dictionary attribute with a default"
    );
    let declaration = Attribute {
        value: None,
        ..Attribute::new("data", "dictionary", Value::Int(0))
    };
    assert!(
        matches!(
            doc_with(declaration).to_usda(),
            Err(WriteError::UnknownType { .. })
        ),
        "dictionary attribute declaration"
    );
    let smuggled = Attribute::new("data", "int", dict);
    assert!(
        matches!(
            doc_with(smuggled).to_usda(),
            Err(WriteError::TypeMismatch { .. })
        ),
        "dictionary value under another type"
    );
    // Legacy capitalized aliases and non-attribute registry entries are
    // not admitted either.
    for type_name in ["Vec3f", "PointFloat", "opaque[]", "dictionary[]"] {
        let declaration = Attribute {
            value: None,
            ..Attribute::new("x", type_name, Value::Int(0))
        };
        assert!(
            matches!(
                doc_with(declaration).to_usda(),
                Err(WriteError::UnknownType { .. })
            ),
            "{type_name} rejected"
        );
    }
}

#[test]
fn identifiers_follow_xid_tables() {
    // U+00B2 is alphanumeric but not XID_Continue; OpenUSD rejects it.
    let superscript = Attribute::new("x\u{b2}", "int", Value::Int(1)).custom();
    assert!(
        matches!(
            doc_with(superscript).to_usda(),
            Err(WriteError::InvalidName { .. })
        ),
        "x\u{b2} rejected"
    );
    let mut doc = doc_with(Attribute::new("a", "int", Value::Int(1)));
    doc.prims[0].name = "x\u{b2}".into();
    assert!(
        matches!(doc.to_usda(), Err(WriteError::InvalidName { .. })),
        "prim name x\u{b2} rejected"
    );
    // U+0301 (combining acute) is XID_Continue.
    let combining = "cafe\u{301}";
    let mut doc = doc_with(Attribute::new(
        alloc::format!("ns:{combining}"),
        "int",
        Value::Int(1),
    ));
    doc.prims[0].name = combining.into();
    let text = doc.to_usda().expect("combining marks are valid");
    let parsed = parse(&text);
    assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
    assert_eq!(parsed.layer.prims[0].name, combining, "prim name re-parses");
}

/// Every character the writer escapes reads back as itself.
#[test]
fn escaped_strings_read_back() {
    let tricky = "say \"hi\" it's \\ \n\t\r\x01\x1f\x7f \u{e9} \u{65e5}";
    let mut prim = Prim::def("Xform", "Root");
    prim.metadata.push(Metadatum::new(
        "customData",
        Value::Dictionary(vec![(tricky.to_string(), Value::String(tricky.into()))]),
    ));
    prim.push_property(Attribute::new("s", "string", Value::String(tricky.into())));
    let text = Document {
        prims: vec![prim],
        ..Document::new()
    }
    .to_usda()
    .unwrap();
    let parsed = parse(&text);
    assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
    let root = &parsed.layer.prims[0];
    let ast::PrimChild::Attribute(attribute) = &root.children[0] else {
        panic!("expected an attribute");
    };
    assert!(matches!(&attribute.default, Some(ast::Value::String(s)) if s == tricky));
    let ast::PrimMeta::Custom(entry) = &root.metadata[0] else {
        panic!("expected customData");
    };
    let ast::MetadataValue::Dictionary(entries) = &entry.value else {
        panic!("expected a dictionary");
    };
    assert_eq!(entries[0].key, tricky);
    assert!(matches!(&entries[0].value, ast::Value::String(s) if s == tricky));
}

#[test]
fn escaped_variant_selections_read_back() {
    // OpenUSD writes a selection's control characters, and a set name
    // that is not an identifier, escaped in quotes, and reads them back.
    let selections = vec![
        ("s \x10".to_string(), "`${V}\x10`".to_string()),
        ("t".to_string(), ".".to_string()),
    ];
    let mut prim = Prim::def("Xform", "Root");
    prim.variant_selections = selections.clone();
    let text = Document {
        prims: vec![prim],
        ..Document::new()
    }
    .to_usda()
    .unwrap();
    assert!(
        text.contains("string \"s \\x10\" = \"`${V}\\x10`\""),
        "{text}"
    );
    let parsed = parse(&text);
    assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
    let ast::PrimMeta::Variants(read) = &parsed.layer.prims[0].metadata[0] else {
        panic!("expected variants");
    };
    let read: Vec<(String, String)> = read
        .iter()
        .map(|s| (s.set_name.to_string(), s.branch_name.to_string()))
        .collect();
    assert_eq!(read, selections);
}

#[test]
fn rejects_nul_in_strings() {
    let nul = Attribute::new("s", "string", Value::String("a\0b".into()));
    assert_eq!(
        doc_with(nul).to_usda(),
        Err(WriteError::NulInString {
            path: "/Root.s".into()
        }),
        "NUL would be truncated by readers"
    );
}

#[test]
fn nested_dictionary_metadata_is_written() {
    let mut prim = Prim::def("Xform", "Root");
    prim.metadata.push(Metadatum::new(
        "customData",
        Value::Dictionary(vec![
            ("exedra:path".to_string(), Value::String("a/b".into())),
            (
                "nested".to_string(),
                Value::Dictionary(vec![("n".to_string(), Value::Int(1))]),
            ),
        ]),
    ));
    let text = Document {
        prims: vec![prim],
        ..Document::new()
    }
    .to_usda()
    .unwrap();
    assert!(
        text.contains("        dictionary nested = {\n            int n = 1\n        }"),
        "{text}"
    );
    assert!(parse(&text).diagnostics.is_empty(), "re-parses");
}

/// A minimal `UsdShade` network: list-op metadata, relationships and
/// connections with and without a default value.
fn shading_doc() -> Document {
    let mut shader = Prim::def("Shader", "Surface");
    shader.push_property(
        Attribute::new("info:id", "token", Value::Token("UsdPreviewSurface".into())).uniform(),
    );
    shader.push_property(
        Attribute::new(
            "inputs:diffuseColor",
            "color3f",
            Value::Float3([0.5, 0.5, 0.5]),
        )
        .with_connection("/Root/Mat/Tex.outputs:rgb"),
    );
    shader.push_property(
        Attribute::declared("inputs:roughness", "float").with_connection("/Root/Mat/Tex.outputs:g"),
    );
    shader.push_property(Attribute::declared("outputs:surface", "token"));
    let mut material = Prim::def("Material", "Mat");
    material.push_property(
        Attribute::declared("outputs:surface", "token")
            .with_connection("/Root/Mat/Surface.outputs:surface"),
    );
    material.children.push(shader);
    let mut mesh = Prim::def("Mesh", "Body");
    mesh.metadata.push(Metadatum::new(
        "apiSchemas",
        Value::TokenListOp(ListOp::prepended(vec!["MaterialBindingAPI".into()])),
    ));
    mesh.push_property(
        Attribute::new(
            "subsetFamily:materialBind:familyType",
            "token",
            Value::Token("partition".into()),
        )
        .uniform(),
    );
    mesh.push_property(Relationship::new("material:binding", "/Root/Mat"));
    mesh.push_property(Relationship {
        targets: None,
        ..Relationship::new("exedra:declared", "/Root").custom()
    });
    mesh.push_property(Relationship {
        targets: Some(ListOp::explicit(vec![
            "/Root/Mat".into(),
            "/Root/Body.points".into(),
        ])),
        ..Relationship::new("exedra:many", "/Root")
    });
    mesh.push_property(Relationship {
        targets: Some(ListOp::explicit(Vec::new())),
        ..Relationship::new("exedra:blocked", "/Root")
    });
    let mut root = Prim::def("Xform", "Root");
    root.children.push(material);
    root.children.push(mesh);
    Document {
        default_prim: Some("Root".into()),
        prims: vec![root],
        ..Document::new()
    }
}

#[test]
fn shading_network_golden_text() {
    let text = shading_doc().to_usda().unwrap();
    let expected = r#"#usda 1.0
(
    defaultPrim = "Root"
)

def Xform "Root"
{
    def Material "Mat"
    {
        token outputs:surface.connect = </Root/Mat/Surface.outputs:surface>

        def Shader "Surface"
        {
            uniform token info:id = "UsdPreviewSurface"
            color3f inputs:diffuseColor = (0.5, 0.5, 0.5)
            color3f inputs:diffuseColor.connect = </Root/Mat/Tex.outputs:rgb>
            float inputs:roughness.connect = </Root/Mat/Tex.outputs:g>
            token outputs:surface
        }
    }

    def Mesh "Body" (
        prepend apiSchemas = ["MaterialBindingAPI"]
    )
    {
        rel exedra:blocked = None
        custom rel exedra:declared
        rel exedra:many = [
            </Root/Mat>,
            </Root/Body.points>,
        ]
        rel material:binding = </Root/Mat>
        uniform token subsetFamily:materialBind:familyType = "partition"
    }
}

"#;
    assert_eq!(text, expected, "writer output");
}

#[test]
fn shading_network_reparses() {
    let text = shading_doc().to_usda().unwrap();
    let parsed = parse(&text);
    assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
    let root = &parsed.layer.prims[0];
    let child = |prim: &ast::Prim<'_>, name: &str| -> usize {
        prim.children
            .iter()
            .position(|c| matches!(c, ast::PrimChild::Prim(p) if p.name == name))
            .unwrap_or_else(|| panic!("{name} child"))
    };
    let ast::PrimChild::Prim(mesh) = &root.children[child(root, "Body")] else {
        unreachable!()
    };
    let ast::PrimMeta::Custom(api) = &mesh.metadata[0] else {
        panic!("apiSchemas metadata: {:?}", mesh.metadata);
    };
    assert_eq!(
        (api.key, api.op),
        ("apiSchemas", ast::ListOpKind::Prepend),
        "prepend apiSchemas"
    );
    let rels: Vec<(&str, bool, Option<Vec<&str>>)> = mesh
        .children
        .iter()
        .filter_map(|c| match c {
            ast::PrimChild::Relationship(r) => Some((r.name, r.custom, r.targets.clone())),
            _ => None,
        })
        .collect();
    assert_eq!(
        rels,
        [
            ("exedra:blocked", false, Some(vec![])),
            ("exedra:declared", true, None),
            (
                "exedra:many",
                false,
                Some(vec!["/Root/Mat", "/Root/Body.points"])
            ),
            ("material:binding", false, Some(vec!["/Root/Mat"])),
        ],
        "relationships"
    );

    let ast::PrimChild::Prim(material) = &root.children[child(root, "Mat")] else {
        unreachable!()
    };
    let ast::PrimChild::Prim(shader) = &material.children[child(material, "Surface")] else {
        unreachable!()
    };
    let statements: Vec<(&str, bool, Option<Vec<&str>>)> = shader
        .children
        .iter()
        .filter_map(|c| match c {
            ast::PrimChild::Attribute(a) => Some((
                a.name,
                a.default.is_some(),
                a.connection.as_ref().map(|c| c.targets.clone()),
            )),
            _ => None,
        })
        .collect();
    assert_eq!(
        statements,
        [
            ("info:id", true, None),
            ("inputs:diffuseColor", true, None),
            (
                "inputs:diffuseColor",
                false,
                Some(vec!["/Root/Mat/Tex.outputs:rgb"])
            ),
            (
                "inputs:roughness",
                false,
                Some(vec!["/Root/Mat/Tex.outputs:g"])
            ),
            ("outputs:surface", false, None),
        ],
        "declarations and connection statements"
    );
}

#[test]
fn rejects_invalid_targets_and_list_ops() {
    for target in [
        "Root/Mat",
        "/",
        "/Root//Mat",
        "/Root/Mat.",
        "/Root{v=a}/Mat",
    ] {
        let mut doc = shading_doc();
        let Property::Relationship(binding) = &mut doc.prims[0].children[1].properties[1] else {
            unreachable!("material:binding is a relationship");
        };
        binding.targets = Some(ListOp::explicit(vec![target.into()]));
        assert_eq!(
            doc.to_usda(),
            Err(WriteError::InvalidTargetPath {
                path: "/Root/Body.material:binding".into(),
                target: target.into()
            }),
            "relationship target {target:?}"
        );
    }
    // A connection may name a prim, as OpenUSD writes it.
    let mut doc = shading_doc();
    first_attribute(&mut doc.prims[0].children[0]).connections =
        Some(ListOp::explicit(vec!["/Root/Mat/Surface".into()]));
    assert!(
        doc.to_usda()
            .unwrap()
            .contains(".connect = </Root/Mat/Surface>"),
        "connection to a prim path"
    );
    // A relationship and an attribute cannot share a name.
    let mut doc = shading_doc();
    doc.prims[0].children[1].push_property(Relationship::new(
        "subsetFamily:materialBind:familyType",
        "/Root",
    ));
    assert!(
        matches!(doc.to_usda(), Err(WriteError::Duplicate { .. })),
        "property names are shared by attributes and relationships"
    );

    let invalid = [
        ListOp::default(),
        ListOp::new()
            .with_explicit(vec!["A".into()])
            .with_prepended(vec!["B".into()]),
    ];
    for op in invalid {
        let mut doc = shading_doc();
        doc.prims[0].children[1].metadata[0].value = Value::TokenListOp(op.clone());
        assert_eq!(
            doc.to_usda(),
            Err(WriteError::InvalidListOp {
                path: "/Root/Body#apiSchemas".into()
            }),
            "{op:?}"
        );
    }
    let op = Value::TokenListOp(ListOp::prepended(vec!["A".into()]));
    let mut doc = shading_doc();
    doc.metadata.push(Metadatum::new("tags", op.clone()));
    assert!(
        doc.to_usda()
            .unwrap()
            .contains("\n    prepend tags = [\"A\"]\n"),
        "a list-op statement in layer metadata"
    );
    let mut doc = shading_doc();
    doc.prims[0].metadata.push(Metadatum::new(
        "customData",
        Value::Dictionary(vec![("k".into(), op.clone())]),
    ));
    assert_eq!(
        doc.to_usda(),
        Err(WriteError::DictionaryListOp {
            path: "/Root#customData".into(),
            key: "k".into(),
        }),
        "no list ops in dictionaries in text"
    );
    let mut doc = shading_doc();
    doc.prims[0].push_property(Attribute::new("x", "token[]", op).custom());
    assert!(
        matches!(doc.to_usda(), Err(WriteError::TypeMismatch { .. })),
        "a list op is not an attribute value"
    );
}

#[test]
fn list_op_statements_follow_openusd_order() {
    let mut prim = Prim::new(Specifier::Over, None, "P");
    prim.metadata.push(Metadatum::new(
        "apiSchemas",
        Value::TokenListOp(
            ListOp::new()
                .with_deleted(vec!["D".into()])
                .with_added(vec!["N".into()])
                .with_prepended(vec!["P".into()])
                .with_appended(vec!["A1".into(), "A2".into()])
                .with_reordered(vec!["A2".into(), "P".into()]),
        ),
    ));
    prim.metadata.push(Metadatum::new(
        "exedraTags",
        Value::TokenListOp(ListOp::explicit(Vec::new())),
    ));
    let text = Document {
        prims: vec![prim],
        ..Document::new()
    }
    .to_usda()
    .unwrap();
    assert!(
        text.contains(concat!(
            "    delete apiSchemas = [\"D\"]\n",
            "    add apiSchemas = [\"N\"]\n",
            "    prepend apiSchemas = [\"P\"]\n",
            "    append apiSchemas = [\"A1\", \"A2\"]\n",
            "    reorder apiSchemas = [\"A2\", \"P\"]\n",
            // An explicit empty list is `None`, as OpenUSD writes it.
            "    exedraTags = None\n",
        )),
        "{text}"
    );
    assert!(parse(&text).diagnostics.is_empty(), "re-parses");
}

/// Reorder statements, list-edited targets and connections, explicit
/// empty lists and a value block.
fn edits_doc() -> Document {
    let mut prim = Prim::def("Xform", "A");
    prim.property_order = Some(vec!["y".into(), "x".into()]);
    prim.prim_order = Some(vec!["D".into(), "C".into()]);
    prim.push_property(Relationship {
        targets: Some(
            ListOp::new()
                .with_deleted(vec!["/A/D".into()])
                .with_prepended(vec!["/A/C".into(), "/A.x".into()]),
        ),
        ..Relationship::new("r", "/A")
    });
    prim.push_property(Attribute::new("x", "float", Value::Block));
    let mut y = Attribute::declared("y", "float");
    y.connections = Some(ListOp::explicit(Vec::new()));
    prim.push_property(y);
    let mut z = Attribute::new("z", "float", Value::Float(1.0)).uniform();
    z.connections = Some(ListOp::new().with_appended(vec!["/A.x".into()]));
    prim.push_property(z);
    let mut s = Relationship {
        targets: Some(ListOp::prepended(vec!["/A/C".into()])),
        ..Relationship::new("s", "/A").custom()
    };
    s.metadata
        .push(Metadatum::new("doc", Value::String("s".into())));
    prim.push_property(s);
    prim.children.push(Prim::def("Scope", "C"));
    prim.children.push(Prim::def("Scope", "D"));
    Document {
        prim_order: Some(vec!["B".into(), "A".into()]),
        prims: vec![prim, Prim::new(Specifier::Over, None, "B")],
        ..Document::new()
    }
}

/// An order of fewer than two names writes no `reorder` statement, as
/// OpenUSD's writer leaves it out (`Sdf_WritePrimNamespaceReorders`,
/// `_WriteLayer`): it reorders nothing, and a name list takes at least
/// one name, so `reorder nameChildren = []` would not read back.
#[test]
fn short_orders_write_nothing() {
    let mut prim = Prim::def("Scope", "A");
    prim.prim_order = Some(Vec::new());
    prim.property_order = Some(vec!["x".into()]);
    let doc = Document {
        prim_order: Some(vec!["A".into()]),
        prims: vec![prim],
        ..Document::new()
    };
    let text = doc.to_usda().unwrap();
    assert_eq!(text, "#usda 1.0\n\ndef Scope \"A\"\n{\n}\n\n");
    assert!(parse(&text).diagnostics.is_empty(), "{text}");
}

#[test]
fn edits_golden_text() {
    let text = edits_doc().to_usda().unwrap();
    let expected = r#"#usda 1.0

reorder rootPrims = ["B", "A"]

def Xform "A"
{
    reorder properties = ["y", "x"]
    reorder nameChildren = ["D", "C"]
    delete rel r = </A/D>
    prepend rel r = [
        </A/C>,
        </A.x>,
    ]
    custom rel s (
        doc = "s"
    )
    prepend rel s = </A/C>
    float x = None
    float y.connect = None
    uniform float z = 1
    append uniform float z.connect = </A.x>

    def Scope "C"
    {
    }

    def Scope "D"
    {
    }
}

over "B"
{
}

"#;
    assert_eq!(text, expected, "writer output");
    let parsed = parse(&text);
    assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
    assert_eq!(
        parsed.layer.root_prim_order,
        Some(vec!["B".into(), "A".into()]),
        "rootPrims"
    );
}

#[test]
fn rejects_misplaced_blocks_and_invalid_edits() {
    let mut doc = edits_doc();
    doc.prims[0]
        .metadata
        .push(Metadatum::new("hidden", Value::Block));
    assert_eq!(
        doc.to_usda(),
        Err(WriteError::MisplacedBlock {
            path: "/A#hidden".into()
        }),
        "a block is not metadata"
    );
    let mut doc = edits_doc();
    doc.prims[0].metadata.push(Metadatum::new(
        "customData",
        Value::Dictionary(vec![("k".into(), Value::Block)]),
    ));
    assert!(
        matches!(doc.to_usda(), Err(WriteError::MisplacedBlock { .. })),
        "a block is not a dictionary value"
    );
    let mut doc = edits_doc();
    let Property::Relationship(r) = &mut doc.prims[0].properties[0] else {
        unreachable!("r is a relationship");
    };
    r.targets = Some(ListOp::default());
    assert!(
        doc.to_usda().unwrap().contains("\n    rel r\n"),
        "an emptied edit list declares the relationship alone"
    );
    let mut doc = edits_doc();
    let Property::Attribute(z) = &mut doc.prims[0].properties[3] else {
        unreachable!("z is an attribute");
    };
    z.connections = Some(
        ListOp::new()
            .with_explicit(vec!["/A.x".into()])
            .with_prepended(vec!["/A.y".into()]),
    );
    assert!(
        matches!(doc.to_usda(), Err(WriteError::InvalidListOp { .. })),
        "explicit connections cannot also edit"
    );
    let mut doc = edits_doc();
    doc.prims[0].prim_order = Some(vec!["C".into(), "C".into()]);
    assert!(
        matches!(doc.to_usda(), Err(WriteError::Duplicate { .. })),
        "a reorder names each child once"
    );
    let mut doc = edits_doc();
    doc.prims[0].property_order = Some(vec!["a.b".into()]);
    assert!(
        matches!(doc.to_usda(), Err(WriteError::InvalidName { .. })),
        "reordered properties are property names"
    );
}

#[test]
fn comments_are_bare_strings_and_reserved_keys_are_rejected() {
    let mut prim = Prim::new(Specifier::Over, None, "P");
    prim.metadata.push(Metadatum::new(
        "comment",
        Value::String("say \"hi\"".into()),
    ));
    prim.push_property(
        Attribute::declared("a", "int").with_metadata("comment", Value::String("attr".into())),
    );
    let doc = Document {
        metadata: vec![Metadatum::new("comment", Value::String("layer".into()))],
        prims: vec![prim],
        ..Document::new()
    };
    let text = doc.to_usda().unwrap();
    let expected = r#"#usda 1.0
(
    "layer"
)

over "P" (
    'say "hi"'
)
{
    int a (
        "attr"
    )
}

"#;
    assert_eq!(text, expected, "comments");
    assert!(parse(&text).diagnostics.is_empty(), "re-parses");

    let mut bad = doc.clone();
    bad.metadata[0].value = Value::Int(1);
    assert_eq!(
        bad.to_usda(),
        Err(WriteError::CommentNotText { path: "/".into() }),
        "a comment is text"
    );
    for key in ["references", "permission", "symmetryFunction", "variants"] {
        let mut bad = doc.clone();
        bad.prims[0]
            .metadata
            .push(Metadatum::new(key, Value::Token("x y".into())));
        assert_eq!(
            bad.to_usda(),
            Err(WriteError::ReservedMetadata {
                path: "/P".into(),
                key: key.into()
            }),
            "{key} has dedicated syntax"
        );
    }
}

/// Arcs are written in OpenUSD's syntax and re-parse; a malformed arc
/// is rejected with its owner's path.
///
/// Spec: AOUSD Core §16.2.17.5 (arc syntax), §16.2.18.3 (sublayers).
#[test]
fn writes_composition_arcs() {
    fn arc(asset: Option<&str>, prim_path: Option<&str>, offset: f64, scale: f64) -> Reference {
        Reference {
            asset_path: asset.map(Into::into),
            prim_path: prim_path.map(Into::into),
            offset: LayerOffset { offset, scale },
            custom_data: Vec::new(),
        }
    }
    let mut prim = Prim::def("Xform", "P");
    prim.metadata
        .push(Metadatum::new("kind", Value::Token("group".into())));
    prim.inherits = Some(ListOp::explicit(vec!["/C".into()]));
    prim.payloads = Some(ListOp::prepended(vec![arc(
        Some("./p.usda"),
        None,
        24.0,
        0.5,
    )]));
    prim.references = Some(
        ListOp::new()
            .with_deleted(vec![arc(Some("./gone.usda"), Some("/G"), 0.0, 1.0)])
            .with_appended(vec![
                arc(None, Some("/C"), 1.0, 1.0),
                arc(None, None, 0.0, 2.0),
            ]),
    );
    prim.specializes = Some(ListOp::explicit(vec![]));
    let doc = Document {
        sublayers: vec![
            SubLayer {
                asset_path: "./a.usda".into(),
                offset: LayerOffset::IDENTITY,
            },
            SubLayer {
                asset_path: "./b.usdc".into(),
                offset: LayerOffset {
                    offset: -1.5,
                    scale: 1.0,
                },
            },
        ],
        prims: vec![prim, Prim::new(Specifier::Class, None, "C")],
        ..Document::new()
    };
    let text = doc.to_usda().unwrap();
    let expected = r#"#usda 1.0
(
    subLayers = [
        @./a.usda@,
        @./b.usdc@ (offset = -1.5)
    ]
)

def Xform "P" (
    inherits = </C>
    kind = "group"
    prepend payload = @./p.usda@ (offset = 24; scale = 0.5)
    delete references = @./gone.usda@</G>
    append references = [
        </C> (offset = 1),
        <> (scale = 2)
    ]
    specializes = None
)
{
}

class "C"
{
}

"#;
    assert_eq!(text, expected, "arcs");
    assert!(parse(&text).diagnostics.is_empty(), "re-parses");

    let bad_arc = |edit: fn(&mut Document)| {
        let mut bad = doc.clone();
        edit(&mut bad);
        bad.to_usda().unwrap_err()
    };
    assert_eq!(
        bad_arc(|d| d.prims[0].inherits = Some(ListOp::explicit(vec!["/C.x".into()]))),
        WriteError::InvalidArcPath {
            path: "/P".into(),
            target: "/C.x".into()
        },
        "an arc names a prim"
    );
    // An arc list op with no edits is a field an edit emptied in
    // place, which OpenUSD writes with no statements
    // (`UsdNamespaceEditor` deleting the prim an inherit names).
    let mut emptied = Document::default();
    let mut prim = Prim::new(Specifier::Def, None, "P");
    prim.inherits = Some(ListOp::default());
    emptied.prims.push(prim);
    assert_eq!(
        emptied.to_usda().unwrap(),
        "#usda 1.0\n\ndef \"P\" (\n)\n{\n}\n\n",
        "an emptied arc list op"
    );
    let twice = arc(Some("./r.usda"), Some("/R"), 1.0, 1.0);
    let other = arc(Some("./r.usda"), Some("/R"), 2.0, 1.0);
    for (key, edit) in [
        (
            "inherits",
            (|d: &mut Document| {
                d.prims[0].inherits = Some(ListOp::explicit(vec!["/C".into(), "/C".into()]));
            }) as fn(&mut Document),
        ),
        ("specializes", |d| {
            d.prims[0].specializes = Some(ListOp::prepended(vec!["/C".into(), "/C".into()]));
        }),
        ("references", |d| {
            let r = arc(None, Some("/C"), 0.0, 1.0);
            d.prims[0].references = Some(ListOp::new().with_appended(vec![r.clone(), r]));
        }),
        ("payload", |d| {
            let p = arc(Some("./p.usda"), None, 0.0, 1.0);
            d.prims[0].payloads = Some(ListOp::new().with_deleted(vec![p.clone(), p]));
        }),
    ] {
        assert_eq!(
            bad_arc(edit),
            WriteError::InvalidListOp {
                path: alloc::format!("/P#{key}")
            },
            "{key} repeats an item within one operation"
        );
    }
    // The same item in different operations, and arcs that differ only
    // in their layer offset, are distinct and valid.
    let mut ok = doc.clone();
    ok.prims[0].references = Some(
        ListOp::new()
            .with_deleted(vec![twice.clone()])
            .with_prepended(vec![twice, other]),
    );
    ok.prims[0].inherits = Some(
        ListOp::new()
            .with_deleted(vec!["/C".into()])
            .with_prepended(vec!["/C".into()]),
    );
    let text = ok.to_usda().unwrap();
    assert!(
        text.contains("    delete inherits = </C>\n    prepend inherits = </C>\n"),
        "{text}"
    );
    assert!(parse(&text).diagnostics.is_empty(), "re-parses");
    assert_eq!(
        bad_arc(|d| d.sublayers[0].asset_path = "a\nb".into()),
        WriteError::InvalidAssetPath {
            path: "/".into(),
            asset_path: "a\nb".into()
        },
        "a sublayer asset path is quotable"
    );
    assert_eq!(
        bad_arc(|d| {
            d.prims[0].payloads = Some(ListOp::explicit(vec![Reference {
                asset_path: Some(String::new()),
                prim_path: None,
                offset: LayerOffset::IDENTITY,
                custom_data: Vec::new(),
            }]));
        }),
        WriteError::InvalidAssetPath {
            path: "/P".into(),
            asset_path: String::new()
        },
        "an internal arc has no asset path, not an empty one"
    );
    assert_eq!(
        bad_arc(|d| d.sublayers[1].offset.scale = f64::INFINITY),
        WriteError::InvalidLayerOffset { path: "/".into() },
        "a layer offset is finite"
    );
}

/// Variant sets are written after the children, each variant with its
/// metadata and body; nested sets inside variants; selections and the
/// `variantSets` list op after the arcs.
///
/// Spec: AOUSD Core §7.3.6, §16.2.17.
#[test]
fn writes_variant_sets() {
    let variant = |name: &str| Prim::new(Specifier::Over, None, name);
    let mut summer = variant("summer");
    summer
        .metadata
        .push(Metadatum::new("kind", Value::Token("component".into())));
    summer.references = Some(ListOp::prepended(vec![Reference {
        asset_path: Some("./leaves.usda".into()),
        prim_path: None,
        offset: LayerOffset::IDENTITY,
        custom_data: Vec::new(),
    }]));
    summer.variant_selections = vec![("size".into(), "tall".into())];
    summer.variant_set_names = Some(ListOp::prepended(vec!["size".into()]));
    summer.push_property(Attribute::new("height", "double", Value::Double(4.0)));
    summer.children.push(Prim::def("Mesh", "Canopy"));
    let mut tall = variant("tall");
    tall.push_property(Attribute::new("height", "double", Value::Double(9.0)));
    summer.variant_sets.push(VariantSet {
        name: "size".into(),
        variants: vec![tall],
    });
    let winter = variant("winter");

    let mut tree = Prim::def("Xform", "Tree");
    tree.variant_selections = vec![("season".into(), "summer".into())];
    tree.variant_set_names = Some(ListOp::prepended(vec!["season".into()]));
    tree.children.push(Prim::def("Scope", "Trunk"));
    tree.variant_sets.push(VariantSet {
        name: "season".into(),
        variants: vec![summer, winter],
    });
    let doc = Document {
        prims: vec![tree],
        ..Document::new()
    };
    let text = doc.to_usda().unwrap();
    let expected = r#"#usda 1.0

def Xform "Tree" (
    variants = {
        string season = "summer"
    }
    prepend variantSets = "season"
)
{
    def Scope "Trunk"
    {
    }
    variantSet "season" = {
        "summer" (
            kind = "component"
            prepend references = @./leaves.usda@
            variants = {
                string size = "tall"
            }
            prepend variantSets = "size"
        ) {
            double height = 4

            def Mesh "Canopy"
            {
            }
            variantSet "size" = {
                "tall" {
                    double height = 9

                }
            }

        }
        "winter" {

        }
    }
}

"#;
    assert_eq!(text, expected, "variant sets");
    assert!(parse(&text).diagnostics.is_empty(), "re-parses");

    let bad = |edit: fn(&mut Prim)| {
        let mut bad = doc.clone();
        edit(&mut bad.prims[0]);
        bad.to_usda().unwrap_err()
    };
    assert_eq!(
        bad(|p| p.variant_sets[0].variants[1].specifier = Some(Specifier::Def)),
        WriteError::InvalidVariant {
            path: "/Tree{season=winter}".into()
        },
        "a variant is an untyped over"
    );
    assert_eq!(
        bad(|p| p.variant_sets[0].variants.clear()),
        WriteError::EmptyVariantSet {
            path: "/Tree{season=}".into()
        },
        "a variant set has variants"
    );
    assert_eq!(
        bad(|p| {
            let again = p.variant_sets[0].variants[1].clone();
            p.variant_sets[0].variants.push(again);
        }),
        WriteError::Duplicate {
            path: "/Tree{season=winter}".into()
        },
        "variant names are unique in their set"
    );
    assert_eq!(
        bad(|p| p.variant_sets[0].variants[1].name = "a b".into()),
        WriteError::InvalidName {
            path: "/Tree{season=a b}".into(),
            name: "a b".into()
        },
        "variant names"
    );
    assert_eq!(
        bad(|p| p
            .variant_selections
            .push(("season".into(), "winter".into()))),
        WriteError::Duplicate {
            path: "/Tree#variants/season".into()
        },
        "one selection per set"
    );
    assert_eq!(
        bad(|p| p.variant_set_names = Some(ListOp::default())),
        WriteError::InvalidListOp {
            path: "/Tree#variantSets".into()
        },
        "a variantSets list op says something"
    );
    assert_eq!(
        bad(|p| p.variant_set_names = Some(ListOp::explicit(Vec::new()))),
        WriteError::EmptyExplicitVariantSets {
            path: "/Tree".into()
        },
        "USDA cannot spell an empty explicit variantSets"
    );
    let mut empty_explicit = doc.clone();
    empty_explicit.prims[0].variant_set_names = Some(ListOp::explicit(Vec::new()));
    assert_eq!(
        empty_explicit.validate(),
        Ok(()),
        "the crate format holds an empty explicit variantSets"
    );
    assert_eq!(
        bad(|p| p.variant_sets[0].variants[0].children[0].name = "1".into()),
        WriteError::InvalidName {
            path: "/Tree{season=summer}1".into(),
            name: "1".into()
        },
        "a prim in a variant follows its selection"
    );
    // Set names, the `variantSets` list and variant names take what
    // OpenUSD's text parser reads and its writer writes back: the
    // `VariantName` grammar, where a set name may be empty and a variant
    // name `.`.
    for name in ["a-b", "1a", ".a", "a|b", ""] {
        let mut named = doc.clone();
        named.prims[0].variant_sets[0].name = name.into();
        named.prims[0].variant_set_names = Some(ListOp::prepended(vec![name.into()]));
        let text = named.to_usda().unwrap();
        assert!(
            text.contains(&alloc::format!("variantSet \"{name}\" = {{")),
            "{text}"
        );
        assert!(parse(&text).diagnostics.is_empty(), "{name:?} re-parses");
    }
    let mut dot = doc.clone();
    dot.prims[0].variant_sets[0].variants[0].name = ".".into();
    let dot = dot.to_usda().unwrap();
    assert!(dot.contains("        \".\" (\n"), "{dot}");
    let mut empty_selection = doc.clone();
    empty_selection.prims[0].variant_selections[0].1 = String::new();
    assert!(
        empty_selection
            .to_usda()
            .unwrap()
            .contains("string season = \"\"\n"),
        "an empty selection selects no variant"
    );
}

/// The text OpenUSD 26.11's `SdfLayer::ExportToString` writes for the
/// same strings, dictionary keys and values.
#[test]
fn values_are_spelled_as_openusd_spells_them() {
    let entries = [
        ("b", Value::Bool(true)),
        ("bs", Value::String("back\\slash".into())),
        ("ctl", Value::String("a\u{1}b\u{7f}".into())),
        ("m", Value::String("a\nb".into())),
        ("m2", Value::String("a\n\"b\"".into())),
        ("m3", Value::String("a\nb'\"".into())),
        ("s", Value::String("it's \"q\"".into())),
        ("q", Value::String("say \"hi\"".into())),
        ("tab", Value::String("a\tb".into())),
        ("u", Value::String("\u{e9}t\u{e9}".into())),
        ("\u{e9}t\u{e9}", Value::Int(4)),
        ("class", Value::Int(1)),
    ];
    let mut prim = Prim::new(Specifier::Class, None, "P");
    prim.metadata.push(Metadatum::new(
        "customData",
        Value::Dictionary(entries.map(|(k, v)| (k.to_string(), v)).to_vec()),
    ));
    prim.metadata
        .push(Metadatum::new("hidden", Value::Bool(true)));
    prim.push_property(Attribute::new("a", "bool", Value::Bool(false)));
    prim.push_property(Attribute::new(
        "flags",
        "bool[]",
        Value::BoolArray(vec![true, false].into()),
    ));
    prim.push_property(Attribute::declared("o", "opaque"));
    let text = Document {
        prims: vec![prim],
        ..Document::new()
    }
    .to_usda()
    .unwrap();
    assert_eq!(
        text,
        r#"#usda 1.0

class "P" (
    customData = {
        bool b = 1
        string bs = "back\\slash"
        int class = 1
        string ctl = "a\x01b\x7f"
        string m = """a
b"""
        string m2 = '''a
"b"'''
        string m3 = """a
b'\""""
        string q = 'say "hi"'
        string s = "it's \"q\""
        string tab = "a\tb"
        string u = "été"
        int "été" = 4
    }
    hidden = true
)
{
    bool a = 0
    bool[] flags = [1, 0]
    opaque o
}

"#
    );
    assert!(
        parse(&text).diagnostics.is_empty(),
        "OpenUSD's spelling reads back"
    );
    assert!(
        matches!(
            doc_with(Attribute::new("o", "opaque", Value::Int(1))).to_usda(),
            Err(WriteError::TypeMismatch { .. })
        ),
        "an opaque attribute holds no value"
    );
}
