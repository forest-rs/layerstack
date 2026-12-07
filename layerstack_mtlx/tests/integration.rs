// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Integration tests for `layerstack_mtlx`, verified against OpenUSD 26.11
//! `usdMtlx` (`pxr/usd/usdMtlx/reader.cpp`) conventions.

use std::sync::Arc;

use layerstack::{InMemoryStore, LayerId, Stage, StageOptions, Time, TokenId, Value};
use layerstack_io::usda::save::save_usda;
#[cfg(feature = "io")]
use layerstack_io::{FileFormats, MemoryStorage, OpenOptions, StageDocument};
#[cfg(feature = "io")]
use layerstack_mtlx::MtlxFileFormat;
use layerstack_mtlx::{
    MtlxErrorKind, MtlxOptions, MtlxType, parse_mtlx, parse_mtlx_value, read_mtlx,
    resolve_includes_with, sanitize_usd_identifier, translate_document,
};

#[test]
fn matches_openusd_usd_preview_surface_gold_layout() {
    // Mirrors OpenUSD `usdMtlx` `usd_preview_surface_gold.mtlx` -> `baseline/usd_preview_surface_gold.usda`.
    let xml = r#"<?xml version="1.0"?>
<materialx version="1.39" cms="ocio" colorspace="lin_rec709">
  <UsdPreviewSurface name="SR_gold" type="surfaceshader">
    <input name="diffuseColor" type="color3" value="0.944, 0.776, 0.373" colorspace="srgb_texture" />
    <input name="useSpecularWorkflow" type="integer" value="0" />
    <input name="specularColor" type="color3" value="0, 0, 0" />
    <input name="metallic" type="float" value="1" />
    <input name="roughness" type="float" value="0.02" />
    <input name="ior" type="float" value="50" />
  </UsdPreviewSurface>
  <surfacematerial name="USD_Gold" type="material">
    <input name="surfaceshader" type="surfaceshader" nodename="SR_gold" />
  </surfacematerial>
</materialx>"#;

    let mut store = InMemoryStore::default();
    let result = read_mtlx(
        xml,
        LayerId(1),
        store.tokens(),
        store.paths(),
        &MtlxOptions::default(),
    )
    .expect("read usd_preview_surface_gold mtlx");

    assert!(
        result.diagnostics.is_empty(),
        "unexpected diagnostics: {:?}",
        result.diagnostics
    );

    // Check layer color management metadata matches `reader.cpp:2602-2617`.
    let cms_key = store.tokens().intern("colorManagementSystem");
    assert_eq!(
        result.layer.metadata(cms_key),
        Some(&layerstack::FieldValue::Value(Value::Token(
            store.tokens().intern("ocio")
        )))
    );

    let usda = save_usda(&result.layer, store.tokens(), store.paths())
        .expect("save translated mtlx layer as usda");
    assert!(
        usda.contains("colorManagementSystem = \"ocio\""),
        "missing colorManagementSystem:\n{usda}"
    );
    assert!(
        usda.contains("string colorSpace = \"lin_rec709\""),
        "missing customLayerData.colorSpace:\n{usda}"
    );
    assert!(
        usda.contains("prepend apiSchemas = [\"MaterialXConfigAPI\"]"),
        "missing MaterialXConfigAPI on Material:\n{usda}"
    );
    assert!(
        usda.contains("prepend references = </MaterialX/Shaders/SR_gold>"),
        "missing internal Shader reference:\n{usda}"
    );

    store.insert_layer(result.layer);
    let stage = Stage::compose(&mut store, LayerId(1), StageOptions::default());
    let view = stage.view(&store);

    // `MaterialXConfigAPI` and `config:mtlx:version` live on `Material`, not `/MaterialX`.
    assert!(
        view.attribute("/MaterialX.config:mtlx:version").is_none(),
        "config:mtlx:version must live on Material, not /MaterialX"
    );
    assert_eq!(
        view.attribute("/MaterialX/Materials/USD_Gold.config:mtlx:version")
            .and_then(|a| a.value::<String>(Time::Default)),
        Some(String::from("1.39"))
    );

    // Promoted literal inputs on the Material prim.
    assert_eq!(
        view.attribute("/MaterialX/Materials/USD_Gold.inputs:diffuseColor")
            .and_then(|a| a.value::<[f32; 3]>(Time::Default)),
        Some([0.944, 0.776, 0.373])
    );
    assert_eq!(
        view.attribute("/MaterialX/Materials/USD_Gold.inputs:roughness")
            .and_then(|a| a.value::<f32>(Time::Default)),
        Some(0.02)
    );

    // Explicit `colorSpace` metadata preserved on promoted `inputs:diffuseColor`.
    let color_attr = view
        .attribute("/MaterialX/Materials/USD_Gold.inputs:diffuseColor")
        .expect("diffuseColor");
    match color_attr.metadata("colorSpace").as_ref().map(|r| &r.value) {
        Some(layerstack::ResolvedValue::Scalar(Value::Token(tok))) => {
            assert_eq!(store.tokens().resolve(*tok), "srgb_texture");
        }
        other => panic!("unexpected colorSpace metadata: {other:?}"),
    }

    // Encapsulated shader inherits `info:id` through internal reference to `/MaterialX/Shaders/SR_gold`
    // and connects its inputs to the Material interface.
    let shader_id = view
        .attribute("/MaterialX/Materials/USD_Gold/SR_gold.info:id")
        .and_then(|a| a.value::<TokenId>(Time::Default));
    assert_eq!(
        shader_id.map(|tok| store.tokens().resolve(tok)),
        Some("ND_UsdPreviewSurface_surfaceshader")
    );
    let rough_conns = view
        .attribute("/MaterialX/Materials/USD_Gold/SR_gold.inputs:roughness")
        .expect("shader roughness input")
        .connections();
    assert_eq!(
        rough_conns[0].display(store.paths(), store.tokens()),
        "/MaterialX/Materials/USD_Gold.inputs:roughness"
    );

    let surf_conns = view
        .attribute("/MaterialX/Materials/USD_Gold.outputs:mtlx:surface")
        .expect("outputs:mtlx:surface")
        .connections();
    assert_eq!(
        surf_conns[0].display(store.paths(), store.tokens()),
        "/MaterialX/Materials/USD_Gold/SR_gold.outputs:surface"
    );
}

#[test]
fn matches_openusd_expand_file_prefix_and_nodegraph_encapsulation() {
    // Mirrors OpenUSD `test_ExpandFilePrefix` (`ExpandFilePrefix.mtlx`):
    // inner `fileprefix` overrides outer `fileprefix`, and the consumed
    // `NodeGraph` is internally referenced under `/MaterialX/Materials/<mat>/<ng>`.
    let xml = r#"<?xml version="1.0"?>
<materialx version="1.39">
  <nodegraph name="test_nodegraph" fileprefix="outer_scope/textures/">
    <input name="uv_scale" type="vector2" value="2.0, 2.0" />
    <image name="image_base" type="color3" nodedef="ND_image_color3">
      <input name="file" type="filename" value="base.tif" />
    </image>
    <image name="image_spec" type="float" nodedef="ND_image_float">
      <input name="file" type="filename" fileprefix="inner_scope/textures/" value="spec.tif" />
    </image>
    <multiply name="scaled_uv" type="vector2">
      <input name="in1" type="vector2" value="1.0, 1.0" />
      <input name="in2" type="vector2" interfacename="uv_scale" />
    </multiply>
    <output name="base_out" type="color3" nodename="image_base" />
    <output name="spec_out" type="float" nodename="image_spec" />
  </nodegraph>
  <standard_surface name="Surface" type="surfaceshader">
    <input name="base_color" type="color3" output="base_out" nodegraph="test_nodegraph" />
    <input name="specular" type="float" output="spec_out" nodegraph="test_nodegraph" />
  </standard_surface>
  <displacement name="Disp" type="displacementshader">
    <input name="displacement" type="float" value="0.02" />
  </displacement>
  <surfacematerial name="test_material" type="material">
    <input name="surfaceshader" type="surfaceshader" nodename="Surface" />
    <input name="displacementshader" type="displacementshader" nodename="Disp" />
  </surfacematerial>
</materialx>"#;

    let mut store = InMemoryStore::default();
    let result = read_mtlx(
        xml,
        LayerId(1),
        store.tokens(),
        store.paths(),
        &MtlxOptions::default().with_strict(true),
    )
    .expect("read ExpandFilePrefix mtlx");

    assert_eq!(
        result.dependencies.assets,
        vec![
            String::from("outer_scope/textures/base.tif"),
            String::from("inner_scope/textures/spec.tif"),
        ]
    );

    store.insert_layer(result.layer);
    let stage = Stage::compose(&mut store, LayerId(1), StageOptions::default());
    let view = stage.view(&store);

    // Exact OpenUSD paths under `/MaterialX/Materials/test_material/test_nodegraph/...`!
    let read_asset = |path: &str| {
        view.attribute(path)
            .and_then(|a| {
                a.read(Time::Default, |v| match v {
                    Value::Asset(p) => Some(p.clone()),
                    _ => None,
                })
            })
            .map(|r| r.value)
    };
    assert_eq!(
        read_asset("/MaterialX/Materials/test_material/test_nodegraph/image_base.inputs:file")
            .as_deref(),
        Some("outer_scope/textures/base.tif")
    );
    assert_eq!(
        read_asset("/MaterialX/Materials/test_material/test_nodegraph/image_spec.inputs:file")
            .as_deref(),
        Some("inner_scope/textures/spec.tif")
    );

    // Internal reference composition remaps `interfacename` connections inside the Material!
    let uv_conns = view
        .attribute("/MaterialX/Materials/test_material/test_nodegraph/scaled_uv.inputs:in2")
        .expect("scaled_uv.inputs:in2")
        .connections();
    assert_eq!(
        uv_conns[0].display(store.paths(), store.tokens()),
        "/MaterialX/Materials/test_material/test_nodegraph.inputs:uv_scale"
    );

    // Shader connects to the Material-encapsulated NodeGraph output.
    let base_conns = view
        .attribute("/MaterialX/Materials/test_material/Surface.inputs:base_color")
        .expect("base_color")
        .connections();
    assert_eq!(
        base_conns[0].display(store.paths(), store.tokens()),
        "/MaterialX/Materials/test_material/test_nodegraph.outputs:base_out"
    );

    // Displacement terminal connects to the Material-encapsulated displacement shader.
    let disp_conns = view
        .attribute("/MaterialX/Materials/test_material.outputs:mtlx:displacement")
        .expect("displacement")
        .connections();
    assert_eq!(
        disp_conns[0].display(store.paths(), store.tokens()),
        "/MaterialX/Materials/test_material/Disp.outputs:displacement"
    );
}

#[test]
fn matches_openusd_graphless_and_multioutput_nodes() {
    // Mirrors OpenUSD `GraphlessNodes.mtlx` + `MultiOutputNode.mtlx`.
    let graphless_xml = r#"<?xml version="1.0"?>
<materialx version="1.38">
  <constant name="redClorVal" type="color3">
    <input name="value" type="color3" value="1,0,0" />
  </constant>
  <multiply name="multi1" type="color3">
    <input name="in1" type="color3" nodename="redClorVal" />
    <input name="in2" type="float" value="0.5" />
  </multiply>
  <UsdPreviewSurface name="surface_shader_node" type="surfaceshader">
    <input name="diffuseColor" type="color3" nodename="multi1" />
    <input name="roughness" type="float" value="0.25" />
  </UsdPreviewSurface>
  <surfacematerial name="surface_material_node" type="material">
    <input name="surfaceshader" type="surfaceshader" nodename="surface_shader_node" />
  </surfacematerial>
</materialx>"#;

    let mut store = InMemoryStore::default();
    let res = read_mtlx(
        graphless_xml,
        LayerId(1),
        store.tokens(),
        store.paths(),
        &MtlxOptions::default().with_strict(true),
    )
    .expect("read GraphlessNodes mtlx");
    store.insert_layer(res.layer);
    let stage = Stage::compose(&mut store, LayerId(1), StageOptions::default());
    let view = stage.view(&store);

    // Graphless nodes live under `def NodeGraph "NodeGraphs"` and are internally
    // referenced into `/MaterialX/Materials/surface_material_node/NodeGraphs`.
    assert_eq!(
        view.prim("/MaterialX/NodeGraphs")
            .and_then(|p| p.type_name()),
        Some("NodeGraph")
    );
    let diff_conns = view
        .attribute(
            "/MaterialX/Materials/surface_material_node/surface_shader_node.inputs:diffuseColor",
        )
        .expect("diffuseColor")
        .connections();
    assert_eq!(
        diff_conns[0].display(store.paths(), store.tokens()),
        "/MaterialX/Materials/surface_material_node/NodeGraphs/multi1.outputs:out"
    );
    let multi_id = view
        .attribute("/MaterialX/Materials/surface_material_node/NodeGraphs/multi1.info:id")
        .and_then(|a| a.value::<TokenId>(Time::Default));
    assert_eq!(
        multi_id.map(|tok| store.tokens().resolve(tok)),
        Some("ND_multiply_color3FA")
    );

    // MultiOutput node (`artistic_ior` with `extinction` and `ior` outputs).
    let multi_xml = r#"<?xml version="1.0"?>
<materialx version="1.38">
  <nodegraph name="test_ng">
    <artistic_ior name="artistic_ior" type="multioutput">
      <input name="reflectivity" type="color3" value="1,0,0" />
      <input name="edge_color" type="color3" value="1,1,1" />
    </artistic_ior>
    <extract name="specular" type="float">
      <input name="in" type="color3" nodename="artistic_ior" output="extinction" />
    </extract>
    <extract name="ior" type="float">
      <input name="in" type="color3" nodename="artistic_ior" output="ior" />
    </extract>
    <output name="specular_output" type="float" nodename="specular" />
    <output name="specular_ior_output" type="float" nodename="ior" />
  </nodegraph>
  <standard_surface name="test_sr" type="surfaceshader">
    <input name="specular" type="float" output="specular_output" nodegraph="test_ng" />
    <input name="specular_IOR" type="float" output="specular_ior_output" nodegraph="test_ng" />
  </standard_surface>
  <surfacematerial name="test_m" type="material">
    <input name="surfaceshader" type="surfaceshader" nodename="test_sr" />
  </surfacematerial>
</materialx>"#;

    let mut store2 = InMemoryStore::default();
    let res2 = read_mtlx(
        multi_xml,
        LayerId(2),
        store2.tokens(),
        store2.paths(),
        &MtlxOptions::default().with_strict(true),
    )
    .expect("read MultiOutputNode mtlx");
    store2.insert_layer(res2.layer);
    let stage2 = Stage::compose(&mut store2, LayerId(2), StageOptions::default());
    let view2 = stage2.view(&store2);

    assert!(
        view2
            .attribute("/MaterialX/Materials/test_m/test_ng/artistic_ior.outputs:extinction")
            .is_some(),
        "inferred multioutput `extinction` port missing"
    );
    assert!(
        view2
            .attribute("/MaterialX/Materials/test_m/test_ng/artistic_ior.outputs:ior")
            .is_some(),
        "inferred multioutput `ior` port missing"
    );
    let ext_conns = view2
        .attribute("/MaterialX/Materials/test_m/test_ng/specular.inputs:in")
        .expect("specular.inputs:in")
        .connections();
    assert_eq!(
        ext_conns[0].display(store2.paths(), store2.tokens()),
        "/MaterialX/Materials/test_m/test_ng/artistic_ior.outputs:extinction"
    );
}

#[test]
fn encapsulates_shared_shaders_looks_nodedef_inheritance_custom_types_and_variants() {
    let xml = r#"<?xml version="1.0"?>
<materialx version="1.39">
  <nodedef name="ND_base_custom" node="custom_pbr">
    <input name="tint" type="color3" value="1, 1, 1" />
    <output name="out" type="surfaceshader" />
  </nodedef>
  <nodedef name="ND_child_custom" inherit="ND_base_custom">
    <input name="gain" type="float" value="2.0" />
  </nodedef>

  <custom_pbr name="SR_shared" nodedef="ND_child_custom">
    <input name="tint" value="0.2, 0.4, 0.6" />
    <input name="gain" value="3.5" />
    <input name="custom_port" type="customtype" />
  </custom_pbr>
  <surfacematerial name="M_one" type="material">
    <input name="surfaceshader" type="surfaceshader" nodename="SR_shared" />
  </surfacematerial>
  <surfacematerial name="M_two" type="material">
    <input name="surfaceshader" type="surfaceshader" nodename="SR_shared" />
  </surfacematerial>

  <look name="L_hero">
    <materialassign name="MA_body" material="M_one" geom="/World/Body" />
  </look>

  <variantset name="finish">
    <variant name="glossy">
      <input name="roughness" type="float" value="0.1" />
    </variant>
    <variant name="matte">
      <input name="roughness" type="float" value="0.8" />
    </variant>
  </variantset>
</materialx>"#;

    let mut store = InMemoryStore::default();
    let result = read_mtlx(
        xml,
        LayerId(1),
        store.tokens(),
        store.paths(),
        &MtlxOptions::default(),
    )
    .expect("read shared shader + look + variantset");

    store.insert_layer(result.layer);
    let stage = Stage::compose(&mut store, LayerId(1), StageOptions::default());
    let view = stage.view(&store);

    // Prototype lives under `/MaterialX/Shaders/SR_shared`, AND both materials
    // get encapsulated internal references at `/MaterialX/Materials/{M_one,M_two}/SR_shared`.
    assert!(
        view.prim("/MaterialX/Shaders/SR_shared").is_some(),
        "expected shared shader prototype"
    );
    for mat in ["M_one", "M_two"] {
        assert_eq!(
            view.attribute(&format!("/MaterialX/Materials/{mat}.inputs:tint"))
                .and_then(|a| a.value::<[f32; 3]>(Time::Default)),
            Some([0.2, 0.4, 0.6])
        );
        assert_eq!(
            view.attribute(&format!("/MaterialX/Materials/{mat}.inputs:gain"))
                .and_then(|a| a.value::<f32>(Time::Default)),
            Some(3.5)
        );
        let conns = view
            .attribute(&format!("/MaterialX/Materials/{mat}.outputs:mtlx:surface"))
            .expect("surface output")
            .connections();
        assert_eq!(
            conns[0].display(store.paths(), store.tokens()),
            format!("/MaterialX/Materials/{mat}/SR_shared.outputs:surface")
        );
        // Custom type lowers to `token` with `renderType = "customtype"`.
        let custom = view
            .attribute(&format!("/MaterialX/Materials/{mat}.inputs:custom_port"))
            .expect("custom_port");
        match custom.metadata("renderType").as_ref().map(|r| &r.value) {
            Some(layerstack::ResolvedValue::Scalar(Value::Token(tok))) => {
                assert_eq!(store.tokens().resolve(*tok), "customtype");
            }
            other => panic!("unexpected renderType metadata: {other:?}"),
        }
    }

    // Look material assignment emitted with `MaterialBindingAPI` + `material:binding`.
    let binding_targets = view
        .relationship("/MaterialX/Looks/L_hero/MA_body.material:binding")
        .expect("material:binding rel")
        .targets();
    assert_eq!(
        binding_targets.len(),
        1,
        "expected 1 material binding target"
    );
    assert_eq!(
        binding_targets[0].display(store.paths(), store.tokens()),
        "/MaterialX/Materials/M_one"
    );

    let root_prim = view.prim("/MaterialX").expect("/MaterialX");
    assert_eq!(
        root_prim.variant_names("finish"),
        vec!["glossy", "matte"],
        "expected `finish` variant set"
    );
}

#[test]
fn empty_materialx_document_produces_empty_layer() {
    // Mirrors OpenUSD `test_EmptyMaterialXDocument`.
    let store = InMemoryStore::default();
    let res = read_mtlx(
        r#"<?xml version="1.0"?><materialx version="1.39"></materialx>"#,
        LayerId(1),
        store.tokens(),
        store.paths(),
        &MtlxOptions::default(),
    )
    .expect("empty materialx document succeeds");
    assert!(
        res.layer.prims().is_empty(),
        "empty mtlx must emit no prims"
    );
    assert!(
        res.layer.default_prim().is_none(),
        "empty mtlx has no defaultPrim"
    );
}

#[test]
fn parses_all_scalar_vector_matrix_and_array_types() {
    let store = InMemoryStore::default();
    let tokens = store.tokens();

    assert_eq!(
        parse_mtlx_value(&MtlxType::Boolean, "true", None, 16, tokens).unwrap(),
        Value::Bool(true)
    );
    assert_eq!(
        parse_mtlx_value(&MtlxType::Integer, "-42", None, 16, tokens).unwrap(),
        Value::Int(-42)
    );
    assert_eq!(
        parse_mtlx_value(&MtlxType::Float, "1.5", None, 16, tokens).unwrap(),
        Value::Float(1.5)
    );
    assert_eq!(
        parse_mtlx_value(&MtlxType::Vector2, "1.0, 2.0", None, 16, tokens).unwrap(),
        Value::Vec2f([1.0, 2.0])
    );
    assert_eq!(
        parse_mtlx_value(&MtlxType::Color4, "0.1, 0.2, 0.3, 1.0", None, 16, tokens).unwrap(),
        Value::Vec4f([0.1, 0.2, 0.3, 1.0])
    );
    assert_eq!(
        parse_mtlx_value(&MtlxType::Matrix33, "1,0,0, 0,1,0, 0,0,1", None, 16, tokens).unwrap(),
        Value::Matrix3d(Box::new([1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0]))
    );
    assert_eq!(
        parse_mtlx_value(
            &MtlxType::Matrix44,
            "1,0,0,0, 0,1,0,0, 0,0,1,0, 0,0,0,1",
            None,
            16,
            tokens
        )
        .unwrap(),
        Value::Matrix4d(Box::new([
            1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0
        ]))
    );
    assert_eq!(
        parse_mtlx_value(&MtlxType::Filename, "a/b.png", Some("tex"), 16, tokens).unwrap(),
        Value::Asset(Arc::from("tex/a/b.png"))
    );

    let strings = parse_mtlx_value(
        &MtlxType::StringArray,
        r"alpha, beta\,gamma, delta",
        None,
        16,
        tokens,
    )
    .unwrap();
    let arr = strings.array_ref().expect("string array");
    assert_eq!(arr.len(), 3);
    assert_eq!(
        arr.get(1).as_deref(),
        Some(&Value::String(Arc::from("beta,gamma")))
    );

    let vec3s = parse_mtlx_value(&MtlxType::Color3Array, "1,0,0, 0,1,0", None, 16, tokens).unwrap();
    assert_eq!(vec3s.array_ref().expect("color3 array").len(), 2);

    assert_eq!(sanitize_usd_identifier("SR_paint_01"), "SR_paint_01");
    assert_eq!(sanitize_usd_identifier("123-bad.name"), "_123_bad_name");
}

#[test]
fn resolves_xi_include_and_detects_cycles() {
    let root_xml = r#"<?xml version="1.0"?>
<materialx version="1.39" xmlns:xi="http://www.w3.org/2001/XInclude">
  <xi:include href="lib.mtlx" />
  <custom_shader name="SR_main" type="surfaceshader">
    <input name="strength" value="4.0" />
  </custom_shader>
</materialx>"#;

    let lib_xml = r#"<?xml version="1.0"?>
<materialx version="1.39">
  <nodedef name="ND_custom_shader_surfaceshader" node="custom_shader">
    <input name="strength" type="float" value="1.0" />
    <output name="out" type="surfaceshader" />
  </nodedef>
</materialx>"#;

    let mut doc = parse_mtlx(root_xml).expect("parse root");
    assert_eq!(doc.includes.len(), 1);
    assert_eq!(doc.includes[0].href, "lib.mtlx");

    let opts = MtlxOptions::default();
    resolve_includes_with(&mut doc, &opts, |href| {
        if href == "lib.mtlx" {
            Ok(Some(lib_xml.to_string()))
        } else {
            Ok(None)
        }
    })
    .expect("resolve include");

    let mut store = InMemoryStore::default();
    let res = translate_document(&doc, LayerId(1), store.tokens(), store.paths(), &opts)
        .expect("translate merged doc");
    store.insert_layer(res.layer);
    let stage = Stage::compose(&mut store, LayerId(1), StageOptions::default());
    assert_eq!(
        stage
            .view(&store)
            .attribute("/MaterialX/Shaders/SR_main.inputs:strength")
            .and_then(|a| a.value::<f32>(Time::Default)),
        Some(4.0)
    );

    let cyclic_a = r#"<materialx xmlns:xi="http://www.w3.org/2001/XInclude"><xi:include href="b.mtlx"/></materialx>"#;
    let cyclic_b = r#"<materialx xmlns:xi="http://www.w3.org/2001/XInclude"><xi:include href="b.mtlx"/></materialx>"#;
    let mut cdoc = parse_mtlx(cyclic_a).expect("parse cyclic root");
    let err = resolve_includes_with(&mut cdoc, &opts, |_| Ok(Some(cyclic_b.to_string())))
        .expect_err("expected include cycle error");
    assert_eq!(err.kind, MtlxErrorKind::CyclicReference);
}

#[cfg(feature = "io")]
#[test]
fn mtlx_file_format_loads_directly_and_through_usda_references_and_includes() {
    let mut storage = MemoryStorage::new();
    storage
        .insert(
            "shared.mtlx",
            br#"<?xml version="1.0"?>
<materialx version="1.39">
  <open_pbr_surface name="SR_gold" type="surfaceshader">
    <input name="base_color" type="color3" value="1.0, 0.85, 0.35" />
    <input name="base_metalness" type="float" value="1.0" />
  </open_pbr_surface>
  <surfacematerial name="M_gold" type="material">
    <input name="surfaceshader" type="surfaceshader" nodename="SR_gold" />
  </surfacematerial>
</materialx>"#
                .to_vec(),
        )
        .unwrap();

    storage
        .insert(
            "look.mtlx",
            br#"<?xml version="1.0"?>
<materialx version="1.39" xmlns:xi="http://www.w3.org/2001/XInclude">
  <xi:include href="./shared.mtlx" />
  <standard_surface name="SR_chrome" type="surfaceshader">
    <input name="metalness" type="float" value="1.0" />
  </standard_surface>
  <surfacematerial name="M_chrome" type="material">
    <input name="surfaceshader" type="surfaceshader" nodename="SR_chrome" />
  </surfacematerial>
</materialx>"#
                .to_vec(),
        )
        .unwrap();

    storage
        .insert(
            "scene.usda",
            br#"#usda 1.0
def Xform "World" {
    def Scope "Looks" (
        prepend references = @./look.mtlx@
    ) {}
}
"#
            .to_vec(),
        )
        .unwrap();

    let formats = FileFormats::default()
        .with(Arc::new(MtlxFileFormat::new()))
        .expect("register mtlx format");
    let mut open = OpenOptions::default();
    open.loading.formats = formats;

    let doc =
        StageDocument::open(storage, "scene.usda", open).expect("open scene referencing mtlx");
    let view = doc.view();

    assert!(
        view.prim("/World/Looks/Materials/M_chrome").is_some(),
        "missing M_chrome"
    );
    assert!(
        view.prim("/World/Looks/Materials/M_gold").is_some(),
        "missing xi:include'd M_gold"
    );
    assert_eq!(
        view.attribute("/World/Looks/Materials/M_gold.inputs:base_metalness")
            .and_then(|a| a.value::<f32>(Time::Default)),
        Some(1.0)
    );
}

#[test]
fn parses_bundled_materialx_standard_library() {
    let std_mtlx = include_str!("../../layerstack_schemas/materialx/standard.mtlx");
    let doc = parse_mtlx(std_mtlx).expect("parse bundled standard.mtlx");
    assert!(!doc.node_defs.is_empty(), "expected standard nodedefs");
    assert!(
        doc.node_defs
            .iter()
            .any(|d| d.name == "ND_open_pbr_surface_surfaceshader"),
        "expected OpenPBR Surface nodedef"
    );
    assert!(
        doc.node_defs
            .iter()
            .any(|d| d.name == "ND_standard_surface_surfaceshader"),
        "expected Standard Surface nodedef"
    );
}

#[test]
fn enforces_security_and_resource_limits() {
    let dtd = r#"<!DOCTYPE foo [<!ENTITY x "boom">]><materialx>&x;</materialx>"#;
    let err = parse_mtlx(dtd).expect_err("DTD must be rejected");
    assert_eq!(err.kind, MtlxErrorKind::Unsupported);

    let wrong_root = "<svg></svg>";
    let err = parse_mtlx(wrong_root).expect_err("non-materialx root must fail");
    assert_eq!(err.kind, MtlxErrorKind::InvalidRoot);

    let small_opts = MtlxOptions {
        max_bytes: 16,
        ..MtlxOptions::default()
    };
    let err =
        layerstack_mtlx::parse_mtlx_with_options("<materialx version=\"1.39\"/>", &small_opts)
            .expect_err("byte limit must trigger");
    assert_eq!(err.kind, MtlxErrorKind::LimitExceeded);

    let elem_opts = MtlxOptions {
        max_elements: 2,
        ..MtlxOptions::default()
    };
    let err = layerstack_mtlx::parse_mtlx_with_options(
        r#"<materialx><a name="a"/><b name="b"/><c name="c"/></materialx>"#,
        &elem_opts,
    )
    .expect_err("element limit must trigger");
    assert_eq!(err.kind, MtlxErrorKind::LimitExceeded);

    let cyclic_nd = r#"<materialx>
        <nodedef name="ND_a" inherit="ND_b" type="float"/>
        <nodedef name="ND_b" inherit="ND_a" type="float"/>
    </materialx>"#;
    let store = InMemoryStore::default();
    let err = read_mtlx(
        cyclic_nd,
        LayerId(1),
        store.tokens(),
        store.paths(),
        &MtlxOptions::default(),
    )
    .expect_err("cyclic nodedef must fail");
    assert_eq!(err.kind, MtlxErrorKind::CyclicReference);

    let dangling = r#"<materialx>
        <surfacematerial name="M_bad" type="material">
            <input name="surfaceshader" type="surfaceshader" nodename="DOES_NOT_EXIST" />
        </surfacematerial>
    </materialx>"#;
    let err = read_mtlx(
        dangling,
        LayerId(1),
        store.tokens(),
        store.paths(),
        &MtlxOptions::default().with_strict(true),
    )
    .expect_err("strict mode rejects dangling nodename");
    assert_eq!(err.kind, MtlxErrorKind::InvalidConnection);

    let permissive = read_mtlx(
        dangling,
        LayerId(1),
        store.tokens(),
        store.paths(),
        &MtlxOptions::default().with_strict(false),
    )
    .expect("permissive mode warns on dangling nodename");
    assert_eq!(permissive.diagnostics.len(), 1);
}

#[test]
fn interoperates_with_layerstack_schemas_usd_shade_views_and_mtlx_config() {
    let xml = r#"<?xml version="1.0"?>
<materialx version="1.39">
  <open_pbr_surface name="SR_ceramic" type="surfaceshader">
    <input name="base_color" type="color3" value="0.95, 0.92, 0.88" />
    <input name="specular_roughness" type="float" value="0.15" />
  </open_pbr_surface>
  <surfacematerial name="M_ceramic" type="material">
    <input name="surfaceshader" type="surfaceshader" nodename="SR_ceramic" />
  </surfacematerial>
</materialx>"#;

    let mut store = InMemoryStore::default();
    let schemas = Arc::new(layerstack_schemas::openusd(store.tokens()));
    let read = read_mtlx(
        xml,
        LayerId(1),
        store.tokens(),
        store.paths(),
        &MtlxOptions::default(),
    )
    .expect("read ceramic mtlx");
    store.insert_layer(read.layer);

    let options = StageOptions {
        schemas: Some(schemas),
        ..StageOptions::default()
    };
    let stage = Stage::compose(&mut store, LayerId(1), options);

    let scene = layerstack_schemas::Scene::new(&stage, &store);
    let mat =
        layerstack_schemas::usd_shade::Material::get(&scene, "/MaterialX/Materials/M_ceramic")
            .expect("UsdShadeMaterial");
    let surface_source = mat.compute_surface_source(&["mtlx"]);
    assert_eq!(surface_source.context.as_deref(), Some("mtlx"));
    let shader_path = surface_source.shader.expect("compute mtlx surface shader");
    assert_eq!(
        store.paths().display(shader_path, store.tokens()),
        "/MaterialX/Materials/M_ceramic/SR_ceramic"
    );

    let shader = layerstack_schemas::usd_shade::Shader::get(&scene, shader_path).expect("Shader");
    assert_eq!(
        shader.node_def_api().shader_id(),
        Some("ND_open_pbr_surface_surfaceshader")
    );

    // Verify `MaterialXConfigAPI` is validly applied on the `Material` prim!
    let config = layerstack_schemas::usd_mtlx::MaterialXConfigApi::get(
        &scene,
        "/MaterialX/Materials/M_ceramic",
    )
    .expect("MaterialXConfigAPI must be applied to Material prim");
    assert_eq!(config.config_mtlx_version().as_deref(), Some("1.39"));
}
