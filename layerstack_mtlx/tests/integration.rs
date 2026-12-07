// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Integration tests for `layerstack_mtlx`, verified against OpenUSD 26.11
//! `usdMtlx` (`pxr/usd/usdMtlx/reader.cpp`) conventions.

use std::sync::Arc;

use layerstack::{
    InMemoryStore, LayerId, PathInterner, Stage, StageOptions, Time, TokenId, TokenInterner, Value,
};
use layerstack_io::usda::save::save_usda;
#[cfg(feature = "io")]
use layerstack_io::{FileFormat, FileFormats, MemoryStorage, OpenOptions, StageDocument};
#[cfg(feature = "io")]
use layerstack_mtlx::MtlxFileFormat;
use layerstack_mtlx::{
    MtlxDocument, MtlxError, MtlxErrorKind, MtlxOptions, MtlxReadResult, MtlxType, parse_mtlx,
    parse_mtlx_value, read_mtlx, resolve_includes_with, sanitize_usd_identifier,
    translate_document, write_mtlx,
};

/// [`read_mtlx`], checking that every translated layer saves as USDA: the
/// writer refuses fields and metadata keys a layer cannot carry, which a
/// translation must never author.
fn read_saved(
    xml: &str,
    layer: LayerId,
    tokens: &TokenInterner,
    paths: &PathInterner,
    options: &MtlxOptions,
) -> Result<MtlxReadResult, MtlxError> {
    let result = read_mtlx(xml, layer, tokens, paths, options)?;
    assert_saves(&result, tokens, paths);
    Ok(result)
}

/// [`translate_document`], checking that the layer saves as USDA
/// ([`read_saved`]).
fn translate_saved(
    document: &MtlxDocument,
    layer: LayerId,
    tokens: &TokenInterner,
    paths: &PathInterner,
    options: &MtlxOptions,
) -> Result<MtlxReadResult, MtlxError> {
    let result = translate_document(document, layer, tokens, paths, options)?;
    assert_saves(&result, tokens, paths);
    Ok(result)
}

fn assert_saves(result: &MtlxReadResult, tokens: &TokenInterner, paths: &PathInterner) {
    if let Err(error) = save_usda(&result.layer, tokens, paths) {
        panic!("translated layer must save as usda: {error:?}");
    }
}

/// Every layer `doc` opened, `.mtlx` ones through [`MtlxFileFormat`]
/// included, saves as USDA ([`read_saved`]).
#[cfg(feature = "io")]
fn assert_document_saves<S: layerstack_io::Storage>(doc: &StageDocument<S>) {
    let store = doc.store();
    for layer in store.layers() {
        if let Err(error) = save_usda(layer, store.tokens(), store.paths()) {
            panic!("opened layer must save as usda: {error:?}");
        }
    }
}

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
    let result = read_saved(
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
    let result = read_saved(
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
    let res = read_saved(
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
    let res2 = read_saved(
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
    let result = read_saved(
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

    // OpenUSD 26.11 `Looks.usda` layout: implicit `geom_1` collection under
    // `/MaterialX/Collections`, `MaterialBindingAPI` collection binding on
    // `/MaterialX/Looks/L_hero`, material reference under `/MaterialX/Looks/L_hero/Materials/MA_body`,
    // and `/ModelRoot` `LookVariant` variant set.
    let coll_includes = view
        .relationship("/MaterialX/Collections.collection:geom_1:includes")
        .expect("implicit geom_1 collection")
        .targets();
    assert_eq!(
        coll_includes[0].display(store.paths(), store.tokens()),
        "/MaterialX/Collections/World/Body"
    );

    let binding_targets = view
        .relationship("/MaterialX/Looks/L_hero.material:binding:collection:MA_body")
        .expect("collection material binding rel")
        .targets();
    assert_eq!(
        binding_targets.len(),
        2,
        "expected [collection, material] targets"
    );
    assert_eq!(
        binding_targets[0].display(store.paths(), store.tokens()),
        "/MaterialX/Looks/L_hero.collection:geom_1"
    );
    assert_eq!(
        binding_targets[1].display(store.paths(), store.tokens()),
        "/MaterialX/Looks/L_hero/Materials/MA_body"
    );

    let model_root = view.prim("/ModelRoot").expect("/ModelRoot");
    assert_eq!(
        model_root.variant_names("LookVariant"),
        vec!["L_hero"],
        "expected LookVariant on /ModelRoot"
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
    let res = read_saved(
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
    let res = translate_saved(&doc, LayerId(1), store.tokens(), store.paths(), &opts)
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
    assert_document_saves(&doc);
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
    let err = read_saved(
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
    let err = read_saved(
        dangling,
        LayerId(1),
        store.tokens(),
        store.paths(),
        &MtlxOptions::default().with_strict(true),
    )
    .expect_err("strict mode rejects dangling nodename");
    assert_eq!(err.kind, MtlxErrorKind::InvalidConnection);

    let permissive = read_saved(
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
    let read = read_saved(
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

#[test]
fn lowers_channel_swizzles_on_inputs_and_outputs() {
    let xml = r#"<?xml version="1.0"?>
<materialx version="1.39">
  <nodegraph name="NG_swiz">
    <image name="tex_rgba" type="color4">
      <input name="file" type="filename" value="albedo.png" />
    </image>
    <constant name="mask_val" type="float">
      <input name="value" type="float" value="0.5" />
    </constant>
    <multiply name="mul_rgb" type="color3">
      <input name="in1" type="color3" nodename="tex_rgba" channels="bgr" />
      <input name="in2" type="color3" nodename="mask_val" channels="xxx" />
    </multiply>
    <output name="out_alpha" type="float" nodename="tex_rgba" channels="a" />
    <output name="out_rgb" type="color3" nodename="mul_rgb" />
  </nodegraph>
  <standard_surface name="SR_swiz" type="surfaceshader">
    <input name="base_color" type="color3" nodegraph="NG_swiz" output="out_rgb" />
    <input name="specular_roughness" type="float" nodegraph="NG_swiz" output="out_alpha" />
  </standard_surface>
  <surfacematerial name="M_swiz" type="material">
    <input name="surfaceshader" type="surfaceshader" nodename="SR_swiz" />
  </surfacematerial>
</materialx>"#;

    let mut store = InMemoryStore::default();
    let res = read_saved(
        xml,
        LayerId(1),
        store.tokens(),
        store.paths(),
        &MtlxOptions::default().with_strict(true),
    )
    .expect("read swizzle mtlx");
    store.insert_layer(res.layer);

    let stage = Stage::compose(&mut store, LayerId(1), StageOptions::default());
    let view = stage.view(&store);

    // `channels="bgr"` on color4 -> color3 synthesizes `ND_swizzle_color4_color3`.
    let in1_conns = view
        .attribute("/MaterialX/NodeGraphs/NG_swiz/mul_rgb.inputs:in1")
        .expect("mul_rgb.inputs:in1")
        .connections();
    let bgr_path = in1_conns[0].display(store.paths(), store.tokens());
    let bgr_prim = bgr_path.strip_suffix(".outputs:out").expect("swizzle prim");
    assert_eq!(
        view.attribute(&format!("{bgr_prim}.info:id"))
            .and_then(|a| a.value::<TokenId>(Time::Default))
            .map(|t| store.tokens().resolve(t)),
        Some("ND_swizzle_color4_color3")
    );
    assert_eq!(
        view.attribute(&format!("{bgr_prim}.inputs:channels"))
            .and_then(|a| a.value::<String>(Time::Default)),
        Some(String::from("bgr"))
    );

    // `channels="xxx"` on float -> color3 synthesizes `ND_convert_float_color3`.
    let in2_conns = view
        .attribute("/MaterialX/NodeGraphs/NG_swiz/mul_rgb.inputs:in2")
        .expect("mul_rgb.inputs:in2")
        .connections();
    let xxx_path = in2_conns[0].display(store.paths(), store.tokens());
    let xxx_prim = xxx_path.strip_suffix(".outputs:out").expect("convert prim");
    assert_eq!(
        view.attribute(&format!("{xxx_prim}.info:id"))
            .and_then(|a| a.value::<TokenId>(Time::Default))
            .map(|t| store.tokens().resolve(t)),
        Some("ND_convert_float_color3")
    );

    // `channels="a"` on color4 -> float output synthesizes `ND_extract_color4` with `index = 3`.
    let out_alpha_conns = view
        .attribute("/MaterialX/NodeGraphs/NG_swiz.outputs:out_alpha")
        .expect("outputs:out_alpha")
        .connections();
    let alpha_path = out_alpha_conns[0].display(store.paths(), store.tokens());
    let alpha_prim = alpha_path
        .strip_suffix(".outputs:out")
        .expect("extract prim");
    assert_eq!(
        view.attribute(&format!("{alpha_prim}.info:id"))
            .and_then(|a| a.value::<TokenId>(Time::Default))
            .map(|t| store.tokens().resolve(t)),
        Some("ND_extract_color4")
    );
    assert_eq!(
        view.attribute(&format!("{alpha_prim}.inputs:index"))
            .and_then(|a| a.value::<i32>(Time::Default)),
        Some(3)
    );
}

#[test]
fn translates_collections_looks_inheritance_variantassign_and_model_root() {
    let xml = r#"<?xml version="1.0"?>
<materialx version="1.39">
  <standard_surface name="SR_base" type="surfaceshader">
    <input name="base_color" type="color3" value="0.5, 0.5, 0.5" />
  </standard_surface>
  <surfacematerial name="M_base" type="material">
    <input name="surfaceshader" type="surfaceshader" nodename="SR_base" />
  </surfacematerial>
  <surfacematerial name="M_accent" type="material">
    <input name="surfaceshader" type="surfaceshader" nodename="SR_base" />
  </surfacematerial>

  <collection name="C_chassis" includegeom="/World/Chassis, /World/Frame*" excludegeom="/World/Chassis/Bolts" doc="Main body parts" />
  <collection name="C_all" includecollection="C_chassis" includegeom="/World/Trim" />

  <look name="L_default" doc="Base look">
    <materialassign name="MA_global" material="M_base" geom="*" />
    <materialassign name="MA_chassis" material="M_accent" collection="C_chassis">
      <variantassign name="va1" variantset="finish" variant="matte" />
    </materialassign>
  </look>
  <look name="L_hero" inherit="L_default">
    <materialassign name="MA_all" material="M_accent" collection="C_all" />
  </look>
</materialx>"#;

    let mut store = InMemoryStore::default();
    let res = read_saved(
        xml,
        LayerId(1),
        store.tokens(),
        store.paths(),
        &MtlxOptions::default(),
    )
    .expect("read looks + collections mtlx");

    // Glob pattern `/World/Frame*` should emit a warning diagnostic and be discarded.
    assert!(
        res.diagnostics
            .iter()
            .any(|d| d.message.contains("/World/Frame*")),
        "expected glob discard diagnostic, got {:?}",
        res.diagnostics
    );

    store.insert_layer(res.layer);
    let stage = Stage::compose(&mut store, LayerId(1), StageOptions::default());
    let view = stage.view(&store);

    // `/MaterialX/Collections` carries `includes` and `excludes` plus `includecollection`.
    let chassis_inc = view
        .relationship("/MaterialX/Collections.collection:C_chassis:includes")
        .expect("C_chassis includes")
        .targets();
    assert_eq!(chassis_inc.len(), 1);
    assert_eq!(
        chassis_inc[0].display(store.paths(), store.tokens()),
        "/MaterialX/Collections/World/Chassis"
    );
    let chassis_exc = view
        .relationship("/MaterialX/Collections.collection:C_chassis:excludes")
        .expect("C_chassis excludes")
        .targets();
    assert_eq!(
        chassis_exc[0].display(store.paths(), store.tokens()),
        "/MaterialX/Collections/World/Chassis/Bolts"
    );

    let all_inc = view
        .relationship("/MaterialX/Collections.collection:C_all:includes")
        .expect("C_all includes")
        .targets();
    assert_eq!(
        all_inc[0].display(store.paths(), store.tokens()),
        "/MaterialX/Collections.collection:C_chassis"
    );
    assert_eq!(
        all_inc[1].display(store.paths(), store.tokens()),
        "/MaterialX/Collections/World/Trim"
    );

    // Universal `geom="*"` uses direct `material:binding`; collection assign uses
    // `material:binding:collection:MA_chassis` and preserves `<variantassign>`.
    let direct_binding = view
        .relationship("/MaterialX/Looks/L_default.material:binding")
        .expect("direct material:binding")
        .targets();
    assert_eq!(
        direct_binding[0].display(store.paths(), store.tokens()),
        "/MaterialX/Looks/L_default/Materials/MA_global"
    );

    let assign_mat = view
        .prim("/MaterialX/Looks/L_default/Materials/MA_chassis")
        .expect("MA_chassis prim");
    assert_eq!(
        assign_mat.variant_selections().get("finish").copied(),
        Some("matte")
    );

    // `L_hero` inherits from `L_default` via internal reference and therefore
    // composes both `MA_all` and inherited `MA_chassis`!
    assert!(
        view.relationship("/MaterialX/Looks/L_hero.material:binding:collection:MA_all")
            .is_some(),
        "expected MA_all on L_hero"
    );
    assert!(
        view.relationship("/MaterialX/Looks/L_hero.material:binding:collection:MA_chassis")
            .is_some(),
        "expected inherited MA_chassis on L_hero"
    );

    // `/ModelRoot` exposes `LookVariant` with both looks.
    let model_root = view.prim("/ModelRoot").expect("/ModelRoot");
    assert_eq!(
        model_root.variant_names("LookVariant"),
        vec!["L_default", "L_hero"]
    );

    // Cyclic `<look inherit>` must be rejected cleanly with `CyclicReference`.
    let cyclic = r#"<materialx version="1.39">
        <look name="L_a" inherit="L_b" />
        <look name="L_b" inherit="L_a" />
    </materialx>"#;
    let err = read_saved(
        cyclic,
        LayerId(2),
        store.tokens(),
        store.paths(),
        &MtlxOptions::default(),
    )
    .expect_err("cyclic look inheritance must fail");
    assert_eq!(err.kind, MtlxErrorKind::CyclicReference);
}

#[test]
fn translates_functional_nodegraph_local_custom_nodes() {
    // Mirrors OpenUSD `LocalCustomNodes.mtlx` -> `baseline/LocalCustomNodes.usda`.
    let xml = r#"<?xml version="1.0"?>
<materialx version="1.39">
  <nodedef name="ND_myColor" node="myColor">
    <input name="tint" type="color3" value="0.2, 0.5, 0.8" />
    <input name="gain" type="float" value="2.0" />
    <output name="out" type="color3" />
  </nodedef>
  <nodegraph name="NG_myColor" nodedef="ND_myColor">
    <multiply name="mul" type="color3">
      <input name="in1" type="color3" interfacename="tint" />
      <input name="in2" type="float" interfacename="gain" />
    </multiply>
    <output name="out" type="color3" nodename="mul" />
  </nodegraph>
</materialx>"#;

    let mut store = InMemoryStore::default();
    let res = read_saved(
        xml,
        LayerId(1),
        store.tokens(),
        store.paths(),
        &MtlxOptions::default().with_strict(true),
    )
    .expect("read functional nodegraph");
    store.insert_layer(res.layer);

    let stage = Stage::compose(&mut store, LayerId(1), StageOptions::default());
    let view = stage.view(&store);

    // Registered under `/MaterialX/NodeGraphs/ND_myColor` with inputs copied
    // from `<nodedef name="ND_myColor">`.
    assert_eq!(
        view.prim("/MaterialX/NodeGraphs/ND_myColor")
            .and_then(|p| p.type_name()),
        Some("NodeGraph")
    );
    assert_eq!(
        view.attribute("/MaterialX/NodeGraphs/ND_myColor.inputs:tint")
            .and_then(|a| a.value::<[f32; 3]>(Time::Default)),
        Some([0.2, 0.5, 0.8])
    );
    assert_eq!(
        view.attribute("/MaterialX/NodeGraphs/ND_myColor.inputs:gain")
            .and_then(|a| a.value::<f32>(Time::Default)),
        Some(2.0)
    );
    let mul_in1 = view
        .attribute("/MaterialX/NodeGraphs/ND_myColor/mul.inputs:in1")
        .expect("mul.inputs:in1")
        .connections();
    assert_eq!(
        mul_in1[0].display(store.paths(), store.tokens()),
        "/MaterialX/NodeGraphs/ND_myColor.inputs:tint"
    );
}

#[test]
fn synthesizes_and_reuses_default_geomprop_shaders() {
    let xml = r#"<?xml version="1.0"?>
<materialx version="1.39">
  <nodedef name="ND_custom_sample" node="custom_sample">
    <input name="uv" type="vector2" defaultgeomprop="UV0" />
    <input name="uv2" type="vector2" defaultgeomprop="UV0" />
    <input name="nrm" type="vector3" defaultgeomprop="Nworld" />
    <input name="vcol" type="color3" defaultgeomprop="displayColor" />
    <output name="out" type="color3" />
  </nodedef>
  <nodegraph name="NG_gp">
    <custom_sample name="sample" type="color3" nodedef="ND_custom_sample" />
    <output name="out" type="color3" nodename="sample" />
  </nodegraph>
</materialx>"#;

    // Default (`bind_default_geomprops = false`): no synthesized geomprop nodes.
    let mut store_off = InMemoryStore::default();
    let res_off = read_saved(
        xml,
        LayerId(1),
        store_off.tokens(),
        store_off.paths(),
        &MtlxOptions::default(),
    )
    .expect("read without geomprops");
    store_off.insert_layer(res_off.layer);
    let stage_off = Stage::compose(&mut store_off, LayerId(1), StageOptions::default());
    assert!(
        stage_off
            .view(&store_off)
            .prim("/MaterialX/NodeGraphs/NG_gp/geomprop_UV0")
            .is_none(),
        "geomprop nodes must not be synthesized when disabled"
    );

    // Enabled (`bind_default_geomprops = true`): synthesizes & reuses per container.
    let mut store_on = InMemoryStore::default();
    let res_on = read_saved(
        xml,
        LayerId(2),
        store_on.tokens(),
        store_on.paths(),
        &MtlxOptions::default().with_default_geomprops(true),
    )
    .expect("read with geomprops");
    store_on.insert_layer(res_on.layer);
    let stage_on = Stage::compose(&mut store_on, LayerId(2), StageOptions::default());
    let view = stage_on.view(&store_on);

    // Both `uv` and `uv2` reuse the single `geomprop_UV0` (`ND_texcoord_vector2`).
    assert_eq!(
        view.attribute("/MaterialX/NodeGraphs/NG_gp/geomprop_UV0.info:id")
            .and_then(|a| a.value::<TokenId>(Time::Default))
            .map(|t| store_on.tokens().resolve(t)),
        Some("ND_texcoord_vector2")
    );
    assert_eq!(
        view.attribute("/MaterialX/NodeGraphs/NG_gp/sample.inputs:uv")
            .expect("uv")
            .connections()[0]
            .display(store_on.paths(), store_on.tokens()),
        "/MaterialX/NodeGraphs/NG_gp/geomprop_UV0.outputs:out"
    );
    assert_eq!(
        view.attribute("/MaterialX/NodeGraphs/NG_gp/sample.inputs:uv2")
            .expect("uv2")
            .connections()[0]
            .display(store_on.paths(), store_on.tokens()),
        "/MaterialX/NodeGraphs/NG_gp/geomprop_UV0.outputs:out"
    );

    // `Nworld` -> `ND_normal_vector3` with `space = "world"`.
    assert_eq!(
        view.attribute("/MaterialX/NodeGraphs/NG_gp/geomprop_Nworld.info:id")
            .and_then(|a| a.value::<TokenId>(Time::Default))
            .map(|t| store_on.tokens().resolve(t)),
        Some("ND_normal_vector3")
    );
    assert_eq!(
        view.attribute("/MaterialX/NodeGraphs/NG_gp/geomprop_Nworld.inputs:space")
            .and_then(|a| a.value::<String>(Time::Default)),
        Some(String::from("world"))
    );

    // Custom `displayColor` -> `ND_geompropvalue_color3` with `geomprop = "displayColor"`.
    assert_eq!(
        view.attribute("/MaterialX/NodeGraphs/NG_gp/geomprop_displayColor.info:id")
            .and_then(|a| a.value::<TokenId>(Time::Default))
            .map(|t| store_on.tokens().resolve(t)),
        Some("ND_geompropvalue_color3")
    );
    assert_eq!(
        view.attribute("/MaterialX/NodeGraphs/NG_gp/geomprop_displayColor.inputs:geomprop")
            .and_then(|a| a.value::<String>(Time::Default)),
        Some(String::from("displayColor"))
    );
}

#[test]
fn round_trips_materialx_writer_and_preserves_semantics() {
    let xml = r#"<?xml version="1.0"?>
<materialx version="1.39" cms="ocio" cmsconfig="config.ocio" colorspace="lin_rec709">
  <nodegraph name="NG_paint">
    <input name="uv_scale" type="vector2" value="4, 4" />
    <image name="tex_albedo" type="color3">
      <input name="file" type="filename" value="textures/paint.png" colorspace="srgb_texture" />
    </image>
    <multiply name="scaled" type="color3">
      <input name="in1" type="color3" nodename="tex_albedo" />
      <input name="in2" type="float" value="0.9" />
    </multiply>
    <output name="out_color" type="color3" nodename="scaled" />
  </nodegraph>
  <open_pbr_surface name="SR_car" type="surfaceshader" doc="Glossy &amp; metallic &lt;paint&gt;">
    <input name="base_color" type="color3" nodegraph="NG_paint" output="out_color" />
    <input name="base_metalness" type="float" value="0.85" />
    <input name="specular_roughness" type="float" value="0.12" />
  </open_pbr_surface>
  <surfacematerial name="M_car" type="material">
    <input name="surfaceshader" type="surfaceshader" nodename="SR_car" />
  </surfacematerial>
  <collection name="C_panels" includegeom="/World/Door, /World/Hood" excludegeom="/World/Door/Glass" />
  <look name="L_day">
    <materialassign name="MA_panels" material="M_car" collection="C_panels">
      <variantassign name="va1" variantset="trim" variant="sport" />
    </materialassign>
  </look>
  <look name="L_night" inherit="L_day" />
</materialx>"#;

    // Pass 1: `.mtlx` -> Layer -> `.mtlx`
    let store1 = InMemoryStore::default();
    let read1 = read_saved(
        xml,
        LayerId(1),
        store1.tokens(),
        store1.paths(),
        &MtlxOptions::default().with_strict(true),
    )
    .expect("read pass 1");

    let written1 = write_mtlx(&read1.layer, store1.tokens(), store1.paths()).expect("write pass 1");
    let written1_repeat =
        write_mtlx(&read1.layer, store1.tokens(), store1.paths()).expect("write deterministic");
    assert_eq!(written1, written1_repeat, "writer must be deterministic");
    assert!(
        written1.contains("doc=\"Glossy &amp; metallic &lt;paint&gt;\""),
        "expected XML-escaped doc attribute:\n{written1}"
    );

    // Pass 2: written `.mtlx` -> Layer -> Stage::compose
    let mut store2 = InMemoryStore::default();
    let read2 = read_saved(
        &written1,
        LayerId(2),
        store2.tokens(),
        store2.paths(),
        &MtlxOptions::default().with_strict(true),
    )
    .unwrap_or_else(|e| panic!("re-read written mtlx failed ({e}):\n{written1}"));

    // Writing again from the re-read layer must stabilize cleanly.
    let written2 = write_mtlx(&read2.layer, store2.tokens(), store2.paths()).expect("write pass 2");
    assert_eq!(
        written1, written2,
        "second round-trip write should be idempotent"
    );

    store2.insert_layer(read2.layer);
    let stage = Stage::compose(&mut store2, LayerId(2), StageOptions::default());
    let view = stage.view(&store2);

    assert_eq!(
        view.attribute("/MaterialX/Materials/M_car.inputs:base_metalness")
            .and_then(|a| a.value::<f32>(Time::Default)),
        Some(0.85)
    );
    assert_eq!(
        view.attribute("/MaterialX/Materials/M_car.inputs:specular_roughness")
            .and_then(|a| a.value::<f32>(Time::Default)),
        Some(0.12)
    );
    let base_conns = view
        .attribute("/MaterialX/Materials/M_car/SR_car.inputs:base_color")
        .expect("SR_car.inputs:base_color")
        .connections();
    assert_eq!(
        base_conns[0].display(store2.paths(), store2.tokens()),
        "/MaterialX/Materials/M_car/NG_paint.outputs:out_color"
    );
    assert_eq!(
        view.prim("/MaterialX/Looks/L_day/Materials/MA_panels")
            .expect("MA_panels")
            .variant_selections()
            .get("trim")
            .copied(),
        Some("sport")
    );
    assert!(
        view.relationship("/MaterialX/Looks/L_night.material:binding:collection:MA_panels")
            .is_some(),
        "L_night must retain inherited MA_panels binding after round-trip"
    );
}

#[cfg(feature = "io")]
#[test]
fn mtlx_file_format_write_round_trips_sublayers_and_materials() {
    let format = MtlxFileFormat::new();
    let store = InMemoryStore::default();
    let xml = r#"<?xml version="1.0"?>
<materialx version="1.39" xmlns:xi="http://www.w3.org/2001/XInclude">
  <xi:include href="./lib.mtlx" />
  <standard_surface name="SR_steel" type="surfaceshader">
    <input name="metalness" type="float" value="1" />
  </standard_surface>
  <surfacematerial name="M_steel" type="material">
    <input name="surfaceshader" type="surfaceshader" nodename="SR_steel" />
  </surfacematerial>
</materialx>"#;

    let mut read = read_saved(
        xml,
        LayerId(1),
        store.tokens(),
        store.paths(),
        &MtlxOptions::default(),
    )
    .expect("read steel mtlx");
    for href in &read.dependencies.includes {
        read.layer
            .sublayers_mut()
            .push(layerstack::SublayerEntry::unresolved(
                href.clone(),
                layerstack::LayerOffset::IDENTITY,
            ));
    }

    let bytes = format
        .write(&read.layer, store.tokens(), store.paths())
        .expect("FileFormat::write");
    let text = String::from_utf8(bytes).expect("utf-8 mtlx output");
    assert!(
        text.contains("xmlns:xi=\"http://www.w3.org/2001/XInclude\""),
        "missing XInclude namespace:\n{text}"
    );
    assert!(
        text.contains("<xi:include href=\"./lib.mtlx\" />"),
        "missing xi:include element:\n{text}"
    );
    assert!(
        text.contains("<surfacematerial name=\"M_steel\""),
        "missing M_steel:\n{text}"
    );
}

/// Translates `xml` and saves the layer as USDA, which refuses any field or
/// metadata key the layer cannot carry.
fn translate_and_save(xml: &str, options: &MtlxOptions) -> (InMemoryStore, MtlxReadResult, String) {
    let store = InMemoryStore::default();
    let result =
        read_saved(xml, LayerId(1), store.tokens(), store.paths(), options).expect("read mtlx");
    let usda = save_usda(&result.layer, store.tokens(), store.paths())
        .unwrap_or_else(|error| panic!("translated layer must save as usda: {error:?}"));
    (store, result, usda)
}

#[test]
fn input_units_are_not_translated() {
    // OpenUSD's reader translates no `unit` or `unittype` attribute
    // (`pxr/usd/usdMtlx/reader.cpp`, `_SetUIAttributes`).
    let xml = r#"<materialx version="1.39">
  <nodegraph name="NG">
    <constant name="c" type="float">
      <input name="value" type="float" value="2" unit="meter" unittype="distance" />
    </constant>
    <output name="out" type="float" nodename="c" />
  </nodegraph>
</materialx>"#;
    let (_, _, usda) = translate_and_save(xml, &MtlxOptions::default());
    assert!(!usda.contains("unit"), "unit metadata authored:\n{usda}");
    assert!(usda.contains("float inputs:value = 2"), "{usda}");
}

/// A `<nodedef>` implemented by a `<nodegraph>` of the same document, used
/// inside a node graph and as a material's surface shader.
const LOCAL_CUSTOM_NODES: &str = r#"<materialx version="1.39">
  <nodedef name="ND_tint" node="tint">
    <input name="gain" type="float" value="1" />
    <output name="out" type="color3" />
  </nodedef>
  <nodegraph name="NG_tint" nodedef="ND_tint">
    <constant name="c" type="color3"><input name="value" type="color3" value="1,0,0" /></constant>
    <output name="out" type="color3" nodename="c" />
  </nodegraph>
  <nodedef name="ND_plain" node="plain">
    <input name="gain" type="float" value="1" />
    <output name="out" type="surfaceshader" />
  </nodedef>
  <nodegraph name="NG_plain" nodedef="ND_plain">
    <UsdPreviewSurface name="s" type="surfaceshader" />
    <output name="out" type="surfaceshader" nodename="s" />
  </nodegraph>
  <nodegraph name="wrapper">
    <tint name="t" type="color3"><input name="gain" type="float" value="2" /></tint>
    <output name="color" type="color3" nodename="t" />
  </nodegraph>
  <plain name="SR_plain" type="surfaceshader"><input name="gain" type="float" value="3" /></plain>
  <surfacematerial name="M_plain" type="material">
    <input name="surfaceshader" type="surfaceshader" nodename="SR_plain" />
  </surfacematerial>
</materialx>"#;

#[test]
fn local_custom_nodes_author_their_source_asset() {
    // OpenUSD `_IsLocalCustomNode` (`pxr/usd/usdMtlx/reader.cpp`) and
    // `baseline/LocalCustomNodes.usda`: the node keeps `info:id` and names
    // the document and `<nodedef>` as its `mtlx` source; the material's
    // shader carries the source, its prototype the `info:id`.
    let (_, result, usda) = translate_and_save(LOCAL_CUSTOM_NODES, &MtlxOptions::default());
    assert!(!usda.contains("mtlx:nodegraph"), "{usda}");
    let wrapped = r#"def Shader "t"
            {
                uniform token info:id = "ND_tint"
                uniform token info:implementationSource = "sourceAsset"
                uniform asset info:mtlx:sourceAsset = @.@
                uniform token info:mtlx:sourceAsset:subIdentifier = "ND_tint""#;
    assert!(usda.contains(wrapped), "{usda}");
    let material = r#"def Shader "SR_plain" (
                prepend references = </MaterialX/Shaders/SR_plain>
            )
            {
                uniform token info:implementationSource = "sourceAsset"
                uniform asset info:mtlx:sourceAsset = @.@
                uniform token info:mtlx:sourceAsset:subIdentifier = "ND_plain""#;
    assert!(usda.contains(material), "{usda}");
    assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);

    // A document with a location names it; an included definition names its
    // own file, anchored to the including document's directory.
    let store = InMemoryStore::default();
    let mut document = parse_mtlx(LOCAL_CUSTOM_NODES).expect("parse");
    document.source_uri = Some(String::from("/library/materials/nodes.mtlx"));
    document.node_defs[0].source_uri = Some(String::from("./defs/../tint.mtlx"));
    let result = translate_saved(
        &document,
        LayerId(1),
        store.tokens(),
        store.paths(),
        &MtlxOptions::default(),
    )
    .expect("translate");
    let usda = save_usda(&result.layer, store.tokens(), store.paths()).expect("save");
    assert!(
        usda.contains("info:mtlx:sourceAsset = @/library/materials/tint.mtlx@"),
        "{usda}"
    );
    assert!(
        usda.contains("info:mtlx:sourceAsset = @/library/materials/nodes.mtlx@"),
        "{usda}"
    );
}

#[test]
fn custom_nodes_without_a_nodegraph_keep_their_id_and_are_reported() {
    let xml = r#"<materialx version="1.39">
  <nodedef name="ND_bare" node="bare"><output name="out" type="float" /></nodedef>
  <nodegraph name="NG">
    <bare name="b" type="float" />
    <output name="out" type="float" nodename="b" />
  </nodegraph>
</materialx>"#;
    let (_, result, usda) = translate_and_save(xml, &MtlxOptions::default());
    assert!(
        usda.contains(r#"uniform token info:id = "ND_bare""#),
        "{usda}"
    );
    assert!(!usda.contains("sourceAsset"), "{usda}");
    assert_eq!(result.diagnostics.len(), 1, "{:?}", result.diagnostics);
    assert_eq!(result.diagnostics[0].element.as_deref(), Some("b"));
}

#[test]
fn resolved_includes_keep_their_definitions_source() {
    let mut document = parse_mtlx(
        r#"<materialx version="1.39" xmlns:xi="http://www.w3.org/2001/XInclude">
  <xi:include href="lib/tint.mtlx" />
</materialx>"#,
    )
    .expect("parse");
    resolve_includes_with(&mut document, &MtlxOptions::default(), |_| {
        Ok(Some(String::from(LOCAL_CUSTOM_NODES)))
    })
    .expect("resolve includes");
    assert!(
        document
            .node_defs
            .iter()
            .all(|def| def.source_uri.as_deref() == Some("lib/tint.mtlx"))
    );

    // A nested include's definitions name the top-level include they came
    // through, as `MaterialX`'s `readFromXmlFile` records them (the first
    // of `XmlReadOptions::parentXIncludes`).
    let mut document = parse_mtlx(
        r#"<materialx version="1.39" xmlns:xi="http://www.w3.org/2001/XInclude">
  <xi:include href="lib/all.mtlx" />
</materialx>"#,
    )
    .expect("parse");
    resolve_includes_with(&mut document, &MtlxOptions::default(), |href| {
        Ok(Some(String::from(match href {
            "lib/all.mtlx" => {
                r#"<materialx version="1.39" xmlns:xi="http://www.w3.org/2001/XInclude">
  <xi:include href="tint.mtlx" />
</materialx>"#
            }
            _ => LOCAL_CUSTOM_NODES,
        })))
    })
    .expect("resolve includes");
    document.source_uri = Some(String::from("/library/materials/nodes.mtlx"));
    for def in &document.node_defs {
        assert_eq!(def.source_uri.as_deref(), Some("lib/all.mtlx"));
    }
    let store = InMemoryStore::default();
    let result = translate_saved(
        &document,
        LayerId(1),
        store.tokens(),
        store.paths(),
        &MtlxOptions::default(),
    )
    .expect("translate");
    let usda = save_usda(&result.layer, store.tokens(), store.paths()).expect("save");
    assert!(
        usda.contains("info:mtlx:sourceAsset = @/library/materials/lib/all.mtlx@"),
        "{usda}"
    );
}

#[cfg(feature = "io")]
#[test]
fn mtlx_file_format_names_the_layer_as_the_custom_node_source() {
    let mut storage = MemoryStorage::new();
    storage
        .insert("looks/custom.mtlx", LOCAL_CUSTOM_NODES.as_bytes().to_vec())
        .expect("insert");
    let mut open = OpenOptions::default();
    open.loading.formats = FileFormats::default()
        .with(Arc::new(MtlxFileFormat::new()))
        .expect("register mtlx");
    let doc = StageDocument::open(storage, "looks/custom.mtlx", open).expect("open");
    assert_document_saves(&doc);
    let asset = doc
        .view()
        .attribute("/MaterialX/NodeGraphs/wrapper/t.info:mtlx:sourceAsset")
        .and_then(|attr| {
            attr.read(Time::Default, |value| match value {
                Value::Asset(path) => Some(path.clone()),
                _ => None,
            })
        })
        .map(|read| read.value);
    assert_eq!(asset.as_deref(), Some("looks/custom.mtlx"));
}
