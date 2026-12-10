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
use layerstack_io::{
    FileFormat, FileFormats, FormatTarget, MemoryStorage, OpenOptions, StageDocument,
};
#[cfg(feature = "io")]
use layerstack_mtlx::MtlxFileFormat;
use layerstack_mtlx::sdr::ShaderNodeOptions;
use layerstack_mtlx::{
    ImplementationSource, IncludeRequest, Included, MtlxDocument, MtlxError, MtlxErrorKind,
    MtlxOptions, MtlxReadResult, MtlxType, parse_mtlx, parse_mtlx_value, parse_mtlx_with_includes,
    parse_mtlx_with_options, read_mtlx, resolve_includes_with, sanitize_usd_identifier,
    shader_node_for, translate_document, write_mtlx,
};
use layerstack_schemas::sdr::{ShaderNodeLookup, ShaderNodeRegistry};
use layerstack_schemas::usd_shade::Shader;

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
    resolve_includes_with(
        &mut doc,
        &opts,
        by_href(|href| {
            if href == "lib.mtlx" {
                Ok(Some(lib_xml.to_string()))
            } else {
                Ok(None)
            }
        }),
    )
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
    let err = resolve_includes_with(
        &mut cdoc,
        &opts,
        by_href(|_| Ok(Some(cyclic_b.to_string()))),
    )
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
    let err = parse_mtlx_with_options("<materialx version=\"1.39\"/>", &small_opts)
        .expect_err("byte limit must trigger");
    assert_eq!(err.kind, MtlxErrorKind::LimitExceeded);

    let elem_opts = MtlxOptions {
        max_elements: 2,
        ..MtlxOptions::default()
    };
    let err = parse_mtlx_with_options(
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

    let shader = Shader::get(&scene, shader_path).expect("Shader");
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
        .write(&FormatTarget::new(
            &read.layer,
            store.tokens(),
            store.paths(),
        ))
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

/// A loader that knows no locations: each include's text, given by
/// `href`, read at its `href`.
fn by_href(
    mut load: impl FnMut(&str) -> Result<Option<String>, MtlxError>,
) -> impl FnMut(IncludeRequest<'_>) -> Result<Option<Included>, MtlxError> {
    move |include| Ok(load(include.href)?.map(|text| Included::new(include.href, text)))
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
fn a_custom_node_source_asset_finds_its_node_once_registered() {
    // The shader a local custom node translates to names the document and
    // its `<nodedef>` as its `mtlx` source; a host parses the document for
    // that request (`shader_node_for`, as OpenUSD's
    // `SdrRegistry::GetShaderNodeFromAsset` would) and registers the node
    // under the request's key for the next lookup.
    let mut document = parse_mtlx(LOCAL_CUSTOM_NODES).expect("parse");
    document.source_uri = Some(String::from("/library/materials/nodes.mtlx"));
    let mut store = InMemoryStore::default();
    let schemas = Arc::new(layerstack_schemas::openusd(store.tokens()));
    let result = translate_saved(
        &document,
        LayerId(1),
        store.tokens(),
        store.paths(),
        &MtlxOptions::default(),
    )
    .expect("translate");
    store.insert_layer(result.layer);
    let options = StageOptions {
        schemas: Some(schemas),
        ..StageOptions::default()
    };
    let stage = Stage::compose(&mut store, LayerId(1), options);
    let scene = layerstack_schemas::Scene::new(&stage, &store);
    let shader = Shader::get(&scene, "/MaterialX/Materials/M_plain/SR_plain").expect("a shader");

    let mut registry = ShaderNodeRegistry::new();
    let ShaderNodeLookup::UnregisteredAsset(request) = registry.node_for_shader(&shader, "mtlx")
    else {
        panic!("an unregistered source asset");
    };
    assert_eq!(request.sub_identifier.as_deref(), Some("ND_plain"));
    let read = shader_node_for(&document, &request, &ShaderNodeOptions::default());
    assert!(read.issues.is_empty(), "{:?}", read.issues);
    let node = read.nodes.into_iter().next().expect("a node");
    assert_eq!(node.name(), "nodes.mtlx");
    assert_eq!(node.context(), "surface");
    registry.register_source(request.key(), node);
    let found = registry.node_for_shader(&shader, "mtlx");
    assert_eq!(found.node().map(|node| node.identifier()), Some("ND_plain"));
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
    resolve_includes_with(
        &mut document,
        &MtlxOptions::default(),
        by_href(|_| Ok(Some(String::from(LOCAL_CUSTOM_NODES)))),
    )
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
    resolve_includes_with(
        &mut document,
        &MtlxOptions::default(),
        by_href(|href| {
            Ok(Some(String::from(match href {
                "lib/all.mtlx" => {
                    r#"<materialx version="1.39" xmlns:xi="http://www.w3.org/2001/XInclude">
  <xi:include href="tint.mtlx" />
</materialx>"#
                }
                _ => LOCAL_CUSTOM_NODES,
            })))
        }),
    )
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

/// The composed `info:id` of `path`, if authored.
fn info_id(store: &InMemoryStore, view: &layerstack::StageView<'_>, path: &str) -> Option<String> {
    view.attribute(&format!("{path}.info:id"))
        .and_then(|attr| attr.value::<TokenId>(Time::Default))
        .map(|token| store.tokens().resolve(token).to_string())
}

#[test]
fn nodes_take_the_standard_definition_their_input_types_match() {
    // OpenUSD `_FindMatchingNodeDef` (`pxr/usd/usdMtlx/reader.cpp`) over the
    // MaterialX 1.39.5 standard library: category, type, the type of every
    // authored input, and version.
    let xml = r#"<materialx version="1.39">
  <nodegraph name="NG">
    <clamp name="clamp_fa" type="color3"><input name="in" type="color3" value="0.5,0.5,0.5"/><input name="low" type="float" value="0"/><input name="high" type="float" value="1"/></clamp>
    <clamp name="clamp_c3" type="color3"><input name="low" type="color3" value="0,0,0"/></clamp>
    <mix name="mix_c3" type="color3"><input name="fg" type="color3" value="1,1,1"/><input name="mix" type="color3" value="0.5,0.5,0.5"/></mix>
    <mix name="mix_f" type="color3"><input name="fg" type="color3" value="1,1,1"/><input name="mix" type="float" value="0.5"/></mix>
    <power name="power_fa" type="vector3"><input name="in1" type="vector3" value="1,1,1"/><input name="in2" type="float" value="2"/></power>
    <normalmap name="normalmap_f" type="vector3"><input name="scale" type="float" value="1"/></normalmap>
    <normalmap name="normalmap_bare" type="vector3"/>
    <UsdUVTexture name="uv_default" type="multioutput"/>
    <UsdUVTexture name="uv_22" type="multioutput" version="2.2"/>
    <output name="o" type="color3" nodename="clamp_fa"/>
  </nodegraph>
</materialx>"#;
    let (mut store, result, _) = translate_and_save(xml, &MtlxOptions::default());
    assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
    store.insert_layer(result.layer);
    let stage = Stage::compose(&mut store, LayerId(1), StageOptions::default());
    let view = stage.view(&store);
    for (node, id) in [
        ("clamp_fa", "ND_clamp_color3FA"),
        ("clamp_c3", "ND_clamp_color3"),
        ("mix_c3", "ND_mix_color3_color3"),
        ("mix_f", "ND_mix_color3"),
        ("power_fa", "ND_power_vector3FA"),
        ("normalmap_f", "ND_normalmap_float"),
        // Without a distinguishing input both overloads match, and the last
        // one declared that is not marked as a default version wins.
        ("normalmap_bare", "ND_normalmap_vector2"),
        // The explicit default version, and an explicit version.
        ("uv_default", "ND_UsdUVTexture_23"),
        ("uv_22", "ND_UsdUVTexture"),
    ] {
        let path = format!("/MaterialX/NodeGraphs/NG/{node}");
        assert_eq!(info_id(&store, &view, &path).as_deref(), Some(id), "{node}");
    }
    // Outputs come from the definition: version 2.3 has `rgb`, not `rgba`.
    let output = |name: &str| {
        view.attribute(&format!(
            "/MaterialX/NodeGraphs/NG/uv_default.outputs:{name}"
        ))
        .is_some()
    };
    assert!(output("rgb") && output("a") && !output("rgba"));
}

#[test]
fn nodes_without_a_matching_definition_get_no_id_or_outputs() {
    // OpenUSD `_NodeGraphBuilder::_AddNode`: no `info:id`, no outputs, and
    // `_ConnectPorts` leaves a connection to it unconnected. A material's
    // shader no definition matches is not created at all
    // (`_Context::AddShaderNode`), nor is its material terminal.
    let xml = r#"<materialx version="1.39">
  <nodegraph name="NG">
    <unknown_node name="u" type="float"><input name="x" type="float" value="1"/></unknown_node>
    <add name="a" type="float"><input name="in1" type="float" nodename="u"/></add>
    <output name="o" type="float" nodename="a"/>
  </nodegraph>
  <standard_surface name="SR_typo" type="surfaceshader">
    <input name="base_colour" type="color3" value="1,0,0"/>
  </standard_surface>
  <surfacematerial name="M" type="material">
    <input name="surfaceshader" type="surfaceshader" nodename="SR_typo"/>
  </surfacematerial>
</materialx>"#;
    let (mut store, result, usda) = translate_and_save(xml, &MtlxOptions::default());
    let warned: Vec<_> = result
        .diagnostics
        .iter()
        .map(|diagnostic| diagnostic.element.as_deref().unwrap_or_default())
        .collect();
    assert_eq!(
        warned,
        ["SR_typo", "u", "a.in1"],
        "{:?}",
        result.diagnostics
    );
    store.insert_layer(result.layer);
    let stage = Stage::compose(&mut store, LayerId(1), StageOptions::default());
    let view = stage.view(&store);
    assert_eq!(
        info_id(&store, &view, "/MaterialX/NodeGraphs/NG/u"),
        None,
        "{usda}"
    );
    assert_eq!(
        view.attribute("/MaterialX/NodeGraphs/NG/u.inputs:x")
            .and_then(|attr| attr.value::<f32>(Time::Default)),
        Some(1.0)
    );
    assert!(
        view.attribute("/MaterialX/NodeGraphs/NG/u.outputs:out")
            .is_none()
    );
    let in1 = view
        .attribute("/MaterialX/NodeGraphs/NG/a.inputs:in1")
        .expect("a.inputs:in1");
    assert!(in1.connections().is_empty());
    assert!(view.prim("/MaterialX/Shaders/SR_typo").is_none(), "{usda}");
    assert!(
        view.prim("/MaterialX/Materials/M/SR_typo").is_none(),
        "{usda}"
    );
    assert!(view.prim("/MaterialX/Materials/M").is_some(), "{usda}");
    assert!(
        view.attribute("/MaterialX/Materials/M.outputs:mtlx:surface")
            .is_none()
    );

    // In strict mode the dropped connection fails the read.
    let store = InMemoryStore::default();
    let error = read_mtlx(
        xml,
        LayerId(1),
        store.tokens(),
        store.paths(),
        &MtlxOptions::default().with_strict(true),
    )
    .expect_err("strict read");
    assert_eq!(error.kind, MtlxErrorKind::InvalidConnection);
}

#[test]
fn node_graphs_implementing_a_definition_drop_unmatched_nodes() {
    // OpenUSD `_NodeGraphBuilder::_AddNode` drops a node no definition
    // matches only while building a graph with a `<nodedef>` interface,
    // which `_Context::AddNodeGraphWithDef` sets when `NodeGraph::getNodeDef`
    // finds the definition the graph names; a graph naming none is
    // translated like any other, named after itself (`AddNodeGraph`).
    let xml = r#"<materialx version="1.39">
  <nodedef name="ND_glow" node="glow"><output name="out" type="float"/></nodedef>
  <nodegraph name="NG_glow" nodedef="ND_glow">
    <unknown_node name="u" type="float"/>
    <output name="out" type="float" nodename="u"/>
  </nodegraph>
  <nodegraph name="NG_dangling" nodedef="ND_missing">
    <unknown_node name="u" type="float"/>
    <output name="out" type="float" nodename="u"/>
  </nodegraph>
</materialx>"#;
    let (mut store, result, usda) = translate_and_save(xml, &MtlxOptions::default());
    store.insert_layer(result.layer);
    let stage = Stage::compose(&mut store, LayerId(1), StageOptions::default());
    let view = stage.view(&store);
    assert!(
        view.prim("/MaterialX/NodeGraphs/ND_glow/u").is_none(),
        "{usda}"
    );
    assert!(
        view.prim("/MaterialX/NodeGraphs/NG_dangling/u").is_some(),
        "{usda}"
    );
    assert!(view.prim("/MaterialX/NodeGraphs/ND_missing").is_none());
    assert_eq!(
        info_id(&store, &view, "/MaterialX/NodeGraphs/NG_dangling/u"),
        None
    );
}

#[test]
fn implementation_elements_link_definitions_to_node_graphs() {
    // `MaterialX`'s `NodeDef::getImplementation` is the first
    // `<implementation>` or `<nodegraph>` naming the definition, an
    // `<implementation nodegraph>` read as its graph, and
    // `NodeGraph::getNodeDef` falls back to the `<implementation>` naming
    // the graph. OpenUSD's reader asks both (`_IsLocalCustomNode`,
    // `_Context::AddNodeGraphWithDef`).
    let xml = r#"<materialx version="1.39">
  <nodedef name="ND_tint" node="tint">
    <input name="gain" type="float" value="1" />
    <output name="out" type="color3" />
  </nodedef>
  <implementation name="IM_tint" nodedef="ND_tint" nodegraph="NG_tint" />
  <nodegraph name="NG_tint">
    <constant name="c" type="color3"><input name="value" type="color3" value="1,0,0" /></constant>
    <output name="out" type="color3" nodename="c" />
  </nodegraph>
  <nodedef name="ND_coded" node="coded"><output name="out" type="color3" /></nodedef>
  <implementation name="IM_coded_genglsl" nodedef="ND_coded" file="coded.glsl" function="coded" target="genglsl" />
  <nodegraph name="NG_coded" nodedef="ND_coded">
    <constant name="c" type="color3"><input name="value" type="color3" value="0,1,0" /></constant>
    <output name="out" type="color3" nodename="c" />
  </nodegraph>
  <nodegraph name="wrapper">
    <tint name="t" type="color3" />
    <coded name="k" type="color3" />
    <output name="color" type="color3" nodename="t" />
  </nodegraph>
</materialx>"#;
    let document = parse_mtlx(xml).expect("parse");
    let names: Vec<&str> = document
        .implementations
        .iter()
        .map(|implementation| implementation.name.as_str())
        .collect();
    assert_eq!(names, ["IM_tint", "IM_coded_genglsl", "NG_coded"]);
    assert_eq!(
        document
            .node_def_graph("ND_tint")
            .map(|graph| graph.name.as_str()),
        Some("NG_tint")
    );
    // Source code comes first, whatever its target: no graph.
    assert_eq!(
        document
            .node_def_implementation("ND_coded")
            .map(|implementation| &implementation.source),
        Some(&ImplementationSource::Code {
            file: Some(String::from("coded.glsl")),
            function: Some(String::from("coded")),
        })
    );
    assert!(document.node_def_graph("ND_coded").is_none());
    let graph = |name: &str| {
        let graph = document.node_graphs.iter().find(|graph| graph.name == name);
        let def = graph.and_then(|graph| document.node_graph_definition(graph));
        def.map(|def| def.name.as_str())
    };
    assert_eq!(graph("NG_tint"), Some("ND_tint"));
    assert_eq!(graph("NG_coded"), Some("ND_coded"));
    assert_eq!(graph("wrapper"), None);

    let (mut store, result, usda) = translate_and_save(xml, &MtlxOptions::default());
    store.insert_layer(result.layer);
    let stage = Stage::compose(&mut store, LayerId(1), StageOptions::default());
    let view = stage.view(&store);
    // The linked graph implements `ND_tint`: named after it, with its
    // interface, and the node names the document as its source.
    assert!(
        view.attribute("/MaterialX/NodeGraphs/ND_tint.inputs:gain")
            .is_some(),
        "{usda}"
    );
    assert!(
        view.prim("/MaterialX/NodeGraphs/NG_tint").is_none(),
        "{usda}"
    );
    assert!(
        usda.contains(r#"uniform token info:mtlx:sourceAsset:subIdentifier = "ND_tint""#),
        "{usda}"
    );
    // `ND_coded`'s implementation is source code, so its node is no local
    // custom node, though `NG_coded` names it.
    assert!(
        view.prim("/MaterialX/NodeGraphs/ND_coded").is_some(),
        "{usda}"
    );
    assert!(!usda.contains(r#"subIdentifier = "ND_coded""#), "{usda}");
    assert_eq!(result.diagnostics.len(), 1, "{:?}", result.diagnostics);
    assert_eq!(result.diagnostics[0].element.as_deref(), Some("k"));
}

#[test]
fn document_definitions_match_by_type_inputs_and_version() {
    // `MaterialX`'s `Node::getNodeDef` takes the first document definition
    // with the node's type and inputs; a definition of another type is no
    // candidate, even when it is the category's only one.
    let xml = r#"<materialx version="1.39">
  <nodedef name="ND_ramp_float" node="ramp"><input name="t" type="float" value="0"/><output name="out" type="float"/></nodedef>
  <nodedef name="ND_ramp_color3" node="ramp"><input name="t" type="float" value="0"/><output name="out" type="color3"/></nodedef>
  <nodedef name="ND_ramp_color3_v2" node="ramp" version="2.0"><input name="t" type="float" value="0"/><output name="out" type="color3"/></nodedef>
  <nodedef name="ND_glow" node="glow"><output name="out" type="float"/></nodedef>
  <nodedef name="ND_first" node="pulse"><output name="out" type="float"/></nodedef>
  <nodedef name="ND_default" node="pulse" version="2" isdefaultversion="true"><output name="out" type="float"/></nodedef>
  <nodegraph name="NG">
    <ramp name="r_float" type="float"/>
    <pulse name="p" type="float"/>
    <ramp name="r_color" type="color3"><input name="t" type="float" value="0.5"/></ramp>
    <ramp name="r_v2" type="color3" version="2"/>
    <glow name="g_vector" type="vector3"/>
    <output name="o" type="float" nodename="r_float"/>
  </nodegraph>
</materialx>"#;
    let (mut store, result, _) = translate_and_save(xml, &MtlxOptions::default());
    store.insert_layer(result.layer);
    let stage = Stage::compose(&mut store, LayerId(1), StageOptions::default());
    let view = stage.view(&store);
    let id = |node: &str| info_id(&store, &view, &format!("/MaterialX/NodeGraphs/NG/{node}"));
    assert_eq!(id("r_float").as_deref(), Some("ND_ramp_float"));
    assert_eq!(id("r_color").as_deref(), Some("ND_ramp_color3"));
    assert_eq!(id("r_v2").as_deref(), Some("ND_ramp_color3_v2"));
    assert_eq!(id("g_vector"), None);
    // `Node::getNodeDef` takes the first definition without a version
    // before `_FindMatchingNodeDef` would prefer the explicit default.
    assert_eq!(id("p").as_deref(), Some("ND_first"));
    // Four document definitions without a node graph implementation, as
    // OpenUSD warns, and the unmatched node.
    assert_eq!(result.diagnostics.len(), 5, "{:?}", result.diagnostics);
}

/// The composed `info:id` of each node of `/MaterialX/NodeGraphs/NG` that
/// `xml` translates to.
fn graph_ids(xml: &str, nodes: &[&str]) -> Vec<Option<String>> {
    let (mut store, result, _) = translate_and_save(xml, &MtlxOptions::default());
    store.insert_layer(result.layer);
    let stage = Stage::compose(&mut store, LayerId(1), StageOptions::default());
    let view = stage.view(&store);
    nodes
        .iter()
        .map(|node| info_id(&store, &view, &format!("/MaterialX/NodeGraphs/NG/{node}")))
        .collect()
}

#[test]
fn versions_read_as_sdr_version_parses_them() {
    // `SdrVersion` reads each component with `std::stoi`: leading white
    // space is skipped, and a component out of `int` range makes the
    // version invalid, so the node takes the default version.
    let xml = r#"<materialx version="1.39">
  <nodegraph name="NG">
    <UsdUVTexture name="spaced" type="multioutput" version=" 2.2"/>
    <UsdUVTexture name="huge" type="multioutput" version="2.4294967298"/>
    <UsdUVTexture name="three" type="multioutput" version="2.2.0"/>
  </nodegraph>
</materialx>"#;
    assert_eq!(
        graph_ids(xml, &["spaced", "huge", "three"]),
        [
            Some(String::from("ND_UsdUVTexture")),
            Some(String::from("ND_UsdUVTexture_23")),
            Some(String::from("ND_UsdUVTexture_23")),
        ]
    );
}

#[test]
fn connections_reach_only_outputs_the_definition_has() {
    // OpenUSD's `_ConnectPorts` finds a multi-output node's output by name
    // and leaves the input unconnected when there is none: version 2.3 of
    // `UsdUVTexture` has no `rgba`.
    let xml = r#"<materialx version="1.39">
  <nodegraph name="NG">
    <UsdUVTexture name="uv" type="multioutput"/>
    <multiply name="m" type="color4"><input name="in1" type="color4" nodename="uv" output="rgba"/></multiply>
    <output name="o" type="color4" nodename="m"/>
  </nodegraph>
</materialx>"#;
    let (_, result, usda) = translate_and_save(xml, &MtlxOptions::default());
    assert!(!usda.contains("outputs:rgba"), "{usda}");
    assert!(
        result
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.element.as_deref() == Some("m.in1")),
        "{:?}",
        result.diagnostics
    );
    let store = InMemoryStore::default();
    let error = read_mtlx(
        xml,
        LayerId(1),
        store.tokens(),
        store.paths(),
        &MtlxOptions::default().with_strict(true),
    )
    .expect_err("strict read");
    assert_eq!(error.kind, MtlxErrorKind::InvalidConnection);
}

#[test]
fn written_nodes_keep_the_overload_they_were_read_as() {
    // Reading back chooses among a node's overloads of one type by the
    // inputs it authors, so the writer names the definition with
    // `nodedef` where several share the node and type.
    let xml = r#"<materialx version="1.39">
  <nodegraph name="NG">
    <mix name="mix_c3" type="color3"><input name="fg" type="color3" value="1,1,1"/><input name="mix" type="color3" value="0.5,0.5,0.5"/></mix>
    <clamp name="clamp_fa" type="color3"><input name="low" type="float" value="0"/></clamp>
    <constant name="c" type="float"><input name="value" type="float" value="1"/></constant>
    <output name="o" type="color3" nodename="mix_c3"/>
  </nodegraph>
</materialx>"#;
    let store = InMemoryStore::default();
    let result = read_saved(
        xml,
        LayerId(1),
        store.tokens(),
        store.paths(),
        &MtlxOptions::default(),
    )
    .expect("read mtlx");
    let written = write_mtlx(&result.layer, store.tokens(), store.paths()).expect("write mtlx");
    assert!(
        written.contains(r#"<mix name="mix_c3" type="color3" nodedef="ND_mix_color3_color3">"#),
        "{written}"
    );
    assert!(
        written.contains(r#"<constant name="c" type="float">"#),
        "{written}"
    );
    assert_eq!(
        graph_ids(&written, &["mix_c3", "clamp_fa", "c"]),
        [
            Some(String::from("ND_mix_color3_color3")),
            Some(String::from("ND_clamp_color3FA")),
            Some(String::from("ND_constant_float")),
        ]
    );
}

#[test]
fn includes_merge_in_order_ahead_of_the_document() {
    // `MaterialX` imports included documents in order, before the
    // document's own elements, so the first include's definition is the
    // first candidate.
    let mut document = parse_mtlx(
        r#"<materialx version="1.39" xmlns:xi="http://www.w3.org/2001/XInclude">
  <xi:include href="first.mtlx" />
  <xi:include href="second.mtlx" />
  <xi:include href="missing.mtlx" />
  <nodedef name="ND_glow_own" node="glow"><output name="out" type="float"/></nodedef>
  <nodegraph name="NG"><glow name="g" type="float"/><output name="o" type="float" nodename="g"/></nodegraph>
</materialx>"#,
    )
    .expect("parse");
    resolve_includes_with(&mut document, &MtlxOptions::default(), by_href(|href| {
        Ok(match href {
            "missing.mtlx" => None,
            _ => Some(format!(
                r#"<materialx version="1.39"><nodedef name="ND_glow_{}" node="glow"><output name="out" type="float"/></nodedef></materialx>"#,
                href.trim_end_matches(".mtlx")
            )),
        })
    }))
    .expect("resolve includes");
    let names: Vec<&str> = document
        .node_defs
        .iter()
        .map(|def| def.name.as_str())
        .collect();
    assert_eq!(names, ["ND_glow_first", "ND_glow_second", "ND_glow_own"]);
    let merged: Vec<bool> = document
        .includes
        .iter()
        .map(|include| include.merged)
        .collect();
    assert_eq!(merged, [true, true, false]);
}

#[test]
fn nodes_a_document_may_lack_the_definition_of_are_kept() {
    // OpenUSD reads included files into the document and upgrades older
    // documents before matching (`UsdMtlxReadDocument`); a document left
    // with unmerged includes, or one older than 1.39, may use definitions
    // this translation cannot see, so it keeps such nodes and their
    // connections, without an `info:id`.
    let included = r#"<materialx version="1.39" xmlns:xi="http://www.w3.org/2001/XInclude">
  <xi:include href="defs.mtlx" />
  <nodegraph name="NG" nodedef="ND_local">
    <banded name="b" type="float"/>
    <output name="out" type="float" nodename="b"/>
  </nodegraph>
  <nodedef name="ND_local" node="local"><output name="out" type="float"/></nodedef>
  <banded_surface name="SR" type="surfaceshader"><input name="scale" type="vector2" value="6,6"/></banded_surface>
  <surfacematerial name="M" type="material">
    <input name="surfaceshader" type="surfaceshader" nodename="SR"/>
  </surfacematerial>
</materialx>"#;
    let (mut store, result, usda) = translate_and_save(included, &MtlxOptions::default());
    let warned: Vec<_> = result
        .diagnostics
        .iter()
        .filter_map(|diagnostic| diagnostic.element.as_deref())
        .collect();
    assert_eq!(warned, ["SR", "b"], "{:?}", result.diagnostics);
    store.insert_layer(result.layer);
    let stage = Stage::compose(&mut store, LayerId(1), StageOptions::default());
    let view = stage.view(&store);
    assert!(
        view.prim("/MaterialX/NodeGraphs/ND_local/b").is_some(),
        "{usda}"
    );
    assert_eq!(info_id(&store, &view, "/MaterialX/Shaders/SR"), None);
    let terminal = view
        .attribute("/MaterialX/Materials/M.outputs:mtlx:surface")
        .expect("material terminal");
    assert_eq!(terminal.connections().len(), 1, "{usda}");

    // A 1.37 normal map, which reading does not upgrade, still names
    // `space`, which the 1.39 definitions dropped; its connection holds.
    let legacy = r#"<materialx version="1.37">
  <nodegraph name="NG">
    <normalmap name="nm" type="vector3"><input name="space" type="string" value="tangent"/><input name="scale" type="float" value="1"/></normalmap>
    <output name="o" type="vector3" nodename="nm"/>
  </nodegraph>
</materialx>"#;
    let (_, _, usda) = translate_and_save(legacy, &MtlxOptions::default());
    assert!(
        usda.contains("float3 outputs:o.connect = </MaterialX/NodeGraphs/NG/nm.outputs:out>"),
        "{usda}"
    );

    // A 1.38 one is upgraded first, as `MaterialX` reads it: without
    // `space`, it matches its 1.39 definition.
    let upgraded = legacy.replace("1.37", "1.38");
    let (mut store, result, usda) = translate_and_save(&upgraded, &MtlxOptions::default());
    assert_eq!(result.document.upgraded_from.as_deref(), Some("1.38"));
    assert_eq!(result.document.version.as_deref(), Some("1.39"));
    assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
    assert!(!usda.contains("inputs:space"), "{usda}");
    store.insert_layer(result.layer);
    let stage = Stage::compose(&mut store, LayerId(1), StageOptions::default());
    let view = stage.view(&store);
    assert_eq!(
        info_id(&store, &view, "/MaterialX/NodeGraphs/NG/nm").as_deref(),
        Some("ND_normalmap_float")
    );
}

#[test]
fn a_138_document_is_read_as_materialx_reads_it_before_its_upgrade() {
    // `elementFromXml` skips an element whose name a sibling has, and
    // names one without a name after its category; the upgrade then
    // renames the unnamed `atan2`'s inputs as any other's.
    let document = parse_mtlx(
        r#"<materialx version="1.38">
  <atan2 name="a" type="float"><input name="in1" type="float" value="1"/></atan2>
  <atan2 name="a" type="float"><input name="in1" type="float" value="2"/></atan2>
  <atan2 type="float"><input name="in1" type="float" value="3"/></atan2>
</materialx>"#,
    )
    .expect("parse");
    let names: Vec<_> = document
        .nodes
        .iter()
        .map(|node| (node.name.as_str(), node.inputs[0].name.as_str()))
        .collect();
    assert_eq!(names, [("a", "iny"), ("atan21", "iny")]);
    assert_eq!(document.nodes[0].inputs[0].value.as_deref(), Some("1"));
}

#[test]
fn a_138_document_keeps_names_as_written() {
    // `MaterialX` reads names as written, prefix and all: a prefixed
    // `<v:normalmap>` is no `normalmap` to the upgrade, which leaves its
    // `space`. Typed reading still looks names up by local name, as for
    // a document of any other version, so a declared prefix keeps
    // reading as it did.
    let xml = r#"<materialx version="1.38" xmlns:v="urn:example:v">
  <v:normalmap v:name="nm" type="vector3"><input name="space" type="string" value="object"/></v:normalmap>
</materialx>"#;
    let document = parse_mtlx(xml).expect("parse");
    assert_eq!(document.nodes.len(), 1);
    assert_eq!(document.nodes[0].category, "normalmap");
    assert_eq!(document.nodes[0].name, "nm");
    assert_eq!(document.nodes[0].inputs[0].name, "space");
    let current = parse_mtlx(&xml.replace("1.38", "1.39")).expect("parse");
    assert_eq!(current.nodes, document.nodes);
}

#[test]
fn a_current_document_is_lowered_without_the_upgrade_tree() {
    // The limits count the elements reading looks at: a 1.39 `<typedef>`'s
    // members are not among them.
    let xml = r#"<materialx version="1.39"><typedef name="T"><member name="x" type="float"/></typedef></materialx>"#;
    let options = MtlxOptions {
        max_depth: 1,
        ..MtlxOptions::default()
    };
    let document = parse_mtlx_with_options(xml, &options).expect("parse");
    assert_eq!(document.type_defs.len(), 1);
}

#[test]
fn a_float_switch_selector_reads_as_a_cpp_stream_reads_a_float() {
    // MaterialX 1.39.5 reads `4.9999999` as the `float` 5, which selected
    // the first of five inputs, and refuses `6e`, which it leaves.
    let which = |value: &str| {
        let xml = format!(
            r#"<materialx version="1.38"><switch name="s" type="float"><input name="which" type="float" value="{value}"/></switch></materialx>"#
        );
        let document = parse_mtlx(&xml).expect("parse");
        document.nodes[0].inputs[0]
            .value
            .clone()
            .unwrap_or_default()
    };
    assert_eq!(which("4.9999999"), "0");
    assert_eq!(which("4.99999"), "4.99999");
    assert_eq!(which("6e"), "6e");
    assert_eq!(which("0x10"), "0");
}

#[test]
fn a_138_document_is_upgraded_with_what_its_includes_bring_in() {
    // MaterialX 1.39.5 imports `lib.mtlx` before it upgrades the
    // document: a `channels` on the included scalar `f` is dropped, and
    // the new `extract` takes the first free name after the included
    // `swizzle`.
    let lib = r#"<materialx version="1.39">
  <constant name="f" type="float"/>
  <constant name="swizzle" type="color3"/>
</materialx>"#;
    let main = r#"<materialx version="1.38" xmlns:xi="http://www.w3.org/2001/XInclude">
  <xi:include href="lib.mtlx"/>
  <absval name="a" type="float"><input name="in" type="float" nodename="f" channels="r"/></absval>
  <constant name="k" type="color3"/>
  <dot name="d" type="float"><input name="in" type="float" nodename="k" channels="g"/></dot>
</materialx>"#;
    let document = parse_mtlx_with_includes(
        main,
        &MtlxOptions::default(),
        by_href(|href| {
            assert_eq!(href, "lib.mtlx");
            Ok(Some(lib.to_string()))
        }),
    )
    .expect("parse");
    assert!(document.includes[0].merged);
    let nodes: Vec<_> = document
        .nodes
        .iter()
        .map(|node| (node.category.as_str(), node.name.as_str()))
        .collect();
    assert_eq!(
        nodes,
        [
            ("constant", "f"),
            ("constant", "swizzle"),
            ("absval", "a"),
            ("constant", "k"),
            ("extract", "swizzle2"),
            ("dot", "d"),
        ]
    );
    let input = |name: &str| {
        let node = document.nodes.iter().find(|node| node.name == name);
        node.map(|node| node.inputs[0].clone()).expect("node")
    };
    assert_eq!(input("a").node_name.as_deref(), Some("f"));
    assert_eq!(input("a").channels, None);
    assert_eq!(input("d").node_name.as_deref(), Some("swizzle2"));

    // Reading the includes after the document, its upgrade did not see
    // them: the `extract` it named `swizzle` is dropped, as the included
    // element of that name was read first.
    let mut late = parse_mtlx(main).expect("parse");
    resolve_includes_with(
        &mut late,
        &MtlxOptions::default(),
        by_href(|_| Ok(Some(lib.to_string()))),
    )
    .expect("resolve");
    let swizzles: Vec<_> = late
        .nodes
        .iter()
        .filter(|node| node.name == "swizzle")
        .map(|node| node.category.as_str())
        .collect();
    assert_eq!(swizzles, ["constant"]);
}

#[test]
fn document_outputs_are_the_implicit_node_graphs_outputs() {
    // `usdMtlx` builds the implicit node graph over the document: its
    // `<output>`s become the graph's, connected as a graph's are, and a
    // material's shader input naming one by `output` alone reads it. The
    // 1.38 `channels` on `mask` became an `extract` named `swizzle`.
    let xml = r#"<materialx version="1.38">
  <constant name="c" type="color3"/>
  <output name="mask" type="float" nodename="c" channels="g"/>
  <standard_surface name="ss" type="surfaceshader">
    <input name="base" type="float" output="mask"/>
  </standard_surface>
  <surfacematerial name="M" type="material">
    <input name="surfaceshader" type="surfaceshader" nodename="ss"/>
  </surfacematerial>
</materialx>"#;
    let (_, result, usda) = translate_and_save(xml, &MtlxOptions::default());
    assert_eq!(result.document.outputs.len(), 1);
    assert_eq!(
        result.document.outputs[0].node_name.as_deref(),
        Some("swizzle")
    );
    assert!(
        usda.contains("float outputs:mask.connect = </MaterialX/NodeGraphs/swizzle.outputs:out>"),
        "{usda}"
    );
    assert!(
        usda.contains(
            "float inputs:base.connect = </MaterialX/Materials/M/NodeGraphs.outputs:mask>"
        ),
        "{usda}"
    );
}

/// `path` anchored to the directory of `anchor`, `.` and `..` resolved.
#[cfg(feature = "io")]
fn anchored(path: &str, anchor: &str) -> String {
    let mut parts: Vec<&str> = anchor.split('/').collect();
    parts.pop();
    for part in path.split('/') {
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

/// `root` among `files`, read with its includes as [`parse_mtlx_with_includes`]
/// reads them, each found as `MaterialX` finds a loose file (beside the
/// top-level include it is nested in, then beside `root`), and translated
/// from `root`, saved as USDA: what the file format must read it as.
#[cfg(feature = "io")]
fn read_directly(files: &[(&str, &str)], root: &str) -> String {
    let text = |location: &str| {
        files
            .iter()
            .find(|(name, _)| *name == location)
            .map(|(_, text)| String::from(*text))
    };
    let mut document = parse_mtlx_with_includes(
        &text(root).expect("the root"),
        &MtlxOptions::default(),
        |include: IncludeRequest<'_>| {
            let found = [include.top, Some(root)]
                .into_iter()
                .flatten()
                .map(|anchor| anchored(include.href, anchor))
                .find_map(|location| text(&location).map(|text| Included::new(location, text)));
            Ok(found)
        },
    )
    .expect("parse");
    document.source_uri = Some(String::from(root));
    let store = InMemoryStore::default();
    let read = translate_saved(
        &document,
        LayerId(1),
        store.tokens(),
        store.paths(),
        &MtlxOptions::default(),
    )
    .expect("translate");
    save_usda(&read.layer, store.tokens(), store.paths()).expect("save")
}

/// A document over `files` with the `.mtlx` format registered, opening
/// `root`.
#[cfg(feature = "io")]
fn open_mtlx(
    files: &[(&str, &str)],
    root: &str,
) -> Result<StageDocument<MemoryStorage>, layerstack_io::IoError> {
    let mut storage = MemoryStorage::new();
    for (name, text) in files {
        storage
            .insert(name, text.as_bytes().to_vec())
            .expect("insert");
    }
    let mut open = OpenOptions::default();
    open.loading.formats = FileFormats::default()
        .with(Arc::new(MtlxFileFormat::new()))
        .expect("register mtlx");
    StageDocument::open(storage, root, open)
}

/// The root layer of `doc`, saved as USDA.
#[cfg(feature = "io")]
fn root_usda(doc: &StageDocument<MemoryStorage>) -> String {
    let store = doc.store();
    let layer = store.layer(doc.root_layer_id()).expect("root layer");
    save_usda(layer, store.tokens(), store.paths()).expect("save")
}

/// OpenUSD `testUsdMtlxFileFormat` `LocalCustomNodes.mtlx`: a material's
/// shader whose `<nodedef>` an included file declares.
#[cfg(feature = "io")]
const BANDED: &[(&str, &str)] = &[
    (
        "looks/defs.mtlx",
        r#"<materialx version="1.39">
  <nodedef name="ND_banded_surface" node="banded_surface">
    <input name="scale" type="vector2" value="8, 8" />
    <output name="out" type="surfaceshader" />
  </nodedef>
  <nodegraph name="NG_banded_surface" nodedef="ND_banded_surface">
    <UsdPreviewSurface name="surface" type="surfaceshader" />
    <output name="out" type="surfaceshader" nodename="surface" />
  </nodegraph>
</materialx>"#,
    ),
    (
        "looks/looks.mtlx",
        r#"<materialx version="1.39" xmlns:xi="http://www.w3.org/2001/XInclude">
  <xi:include href="./defs.mtlx" />
  <banded_surface name="SR" type="surfaceshader"><input name="scale" type="vector2" value="6,6"/></banded_surface>
  <surfacematerial name="M" type="material">
    <input name="surfaceshader" type="surfaceshader" nodename="SR"/>
  </surfacematerial>
</materialx>"#,
    ),
];

#[cfg(feature = "io")]
#[test]
fn mtlx_file_format_matches_the_definitions_its_includes_declare() {
    // The included file is read into the document's one layer, as
    // `usdMtlx` reads it (`baseline/LocalCustomNodes.usda`): the shader
    // matches the included definition and names it as its source.
    let doc = open_mtlx(BANDED, "looks/looks.mtlx").expect("open");
    assert_document_saves(&doc);
    assert_eq!(doc.load_report().layers, [doc.root_layer_id()]);
    let usda = root_usda(&doc);
    assert_eq!(usda, read_directly(BANDED, "looks/looks.mtlx"));
    assert!(!usda.contains("subLayers"), "{usda}");
    assert!(
        usda.contains(r#"uniform token info:mtlx:sourceAsset:subIdentifier = "ND_banded_surface""#),
        "{usda}"
    );
    assert!(
        usda.contains("uniform asset info:mtlx:sourceAsset = @looks/defs.mtlx@"),
        "{usda}"
    );
    let view = doc.view();
    assert_eq!(
        info_id(
            doc.store(),
            &view,
            "/MaterialX/NodeGraphs/ND_banded_surface/surface"
        )
        .as_deref(),
        Some("ND_UsdPreviewSurface_surfaceshader")
    );
    let dependencies: Vec<(&str, &str)> = doc
        .external_asset_dependencies(doc.root_layer_id())
        .iter()
        .map(|dependency| {
            (
                dependency.identifier.as_deref().expect("read"),
                dependency.asset_path.as_str(),
            )
        })
        .collect();
    assert_eq!(dependencies, [("looks/defs.mtlx", "./defs.mtlx")]);
}

/// OpenUSD `testUsdMtlxFileFormat` `include/Include.mtlx`: a 1.38 document
/// including `Looks/Looks.mtlx`, which includes `SimpleSrf.mtlx` beside it.
/// The included 1.38 document has a `channels` connection to a node of an
/// included type, which its upgrade must see.
#[cfg(feature = "io")]
const NESTED: &[(&str, &str)] = &[
    (
        "include/Include.mtlx",
        r#"<?xml version="1.0"?>
<materialx version="1.38" cms="ocio" colorspace="acescg" xmlns:xi="http://www.w3.org/2001/XInclude">
  <xi:include href="Looks/Looks.mtlx" />
</materialx>"#,
    ),
    (
        "include/Looks/Looks.mtlx",
        r#"<?xml version="1.0"?>
<materialx version="1.38" xmlns:xi="http://www.w3.org/2001/XInclude">
  <xi:include href="SimpleSrf.mtlx" />
  <nodegraph name="NG_tint">
    <dot name="d" type="float"><input name="in" type="float" nodename="k" channels="g"/></dot>
    <output name="out" type="float" nodename="d" />
  </nodegraph>
  <surfacematerial name="Msimple" type="material">
    <input name="surfaceshader" type="surfaceshader" nodename="sr_simple" />
  </surfacematerial>
</materialx>"#,
    ),
    (
        "include/Looks/SimpleSrf.mtlx",
        r#"<?xml version="1.0"?>
<materialx version="1.38">
  <constant name="k" type="color3" />
  <standard_surface name="sr_simple" type="surfaceshader">
    <input name="base" type="float" value="0.6" />
  </standard_surface>
</materialx>"#,
    ),
];

#[cfg(feature = "io")]
#[test]
fn mtlx_file_format_reads_nested_includes_anchored_to_their_own_file() {
    let doc = open_mtlx(NESTED, "include/Include.mtlx").expect("open");
    assert_document_saves(&doc);
    let usda = root_usda(&doc);
    assert_eq!(usda, read_directly(NESTED, "include/Include.mtlx"));
    let view = doc.view();
    assert_eq!(
        view.attribute("/MaterialX/Materials/Msimple.inputs:base")
            .and_then(|a| a.value::<f32>(Time::Default)),
        Some(0.6)
    );
    let dependencies: Vec<(&str, Option<&str>)> = doc
        .external_asset_dependencies(doc.root_layer_id())
        .iter()
        .map(|dependency| {
            (
                dependency.identifier.as_deref().expect("read"),
                dependency.anchor.as_deref(),
            )
        })
        .collect();
    assert_eq!(
        dependencies,
        [
            ("include/Looks/Looks.mtlx", None),
            (
                "include/Looks/SimpleSrf.mtlx",
                Some("include/Looks/Looks.mtlx")
            ),
        ]
    );
}

#[cfg(feature = "io")]
#[test]
fn mtlx_file_format_upgrades_with_what_its_includes_bring_in() {
    // `nodes_a_document_may_lack_the_definition_of_are_kept`'s 1.38
    // document, read as a layer: its upgrade sees the included scalar `f`
    // and the included `swizzle`, as `parse_mtlx_with_includes` reads it.
    let files: &[(&str, &str)] = &[
        (
            "lib.mtlx",
            r#"<materialx version="1.39">
  <constant name="f" type="float"/>
  <constant name="swizzle" type="color3"/>
</materialx>"#,
        ),
        (
            "main.mtlx",
            r#"<materialx version="1.38" xmlns:xi="http://www.w3.org/2001/XInclude">
  <xi:include href="lib.mtlx"/>
  <absval name="a" type="float"><input name="in" type="float" nodename="f" channels="r"/></absval>
  <constant name="k" type="color3"/>
  <dot name="d" type="float"><input name="in" type="float" nodename="k" channels="g"/></dot>
</materialx>"#,
        ),
    ];
    let doc = open_mtlx(files, "main.mtlx").expect("open");
    let usda = root_usda(&doc);
    assert_eq!(usda, read_directly(files, "main.mtlx"));
    // The new `extract` takes the first name the included `swizzle` leaves.
    assert!(usda.contains(r#"def Shader "swizzle2""#), "{usda}");
}

#[cfg(feature = "io")]
#[test]
fn mtlx_file_format_fails_on_a_missing_or_cyclic_include() {
    // `usdMtlx` fails the read of a document whose include it cannot open
    // (`_ReadFromString`'s "Unable to open MaterialX document").
    let missing = open_mtlx(&BANDED[1..], "looks/looks.mtlx").unwrap_err();
    assert_eq!(missing.kind, layerstack_io::IoErrorKind::NotFound);
    assert_eq!(missing.identifier.as_deref(), Some("looks/defs.mtlx"));
    assert!(
        missing
            .message
            .starts_with("`xi:include` of `./defs.mtlx`: "),
        "{missing}"
    );
    let cycle: &[(&str, &str)] = &[
        (
            "a.mtlx",
            r#"<materialx version="1.39" xmlns:xi="http://www.w3.org/2001/XInclude"><xi:include href="sub/b.mtlx"/></materialx>"#,
        ),
        (
            "sub/b.mtlx",
            r#"<materialx version="1.39" xmlns:xi="http://www.w3.org/2001/XInclude"><xi:include href="../a.mtlx"/></materialx>"#,
        ),
    ];
    let error = open_mtlx(cycle, "a.mtlx").unwrap_err();
    assert_eq!(error.kind, layerstack_io::IoErrorKind::Rejected);
    assert!(error.message.contains("is read through itself"), "{error}");
}

#[cfg(feature = "io")]
#[test]
fn mtlx_file_format_reads_a_layer_again_when_an_include_changes() {
    let mut doc = open_mtlx(BANDED, "looks/looks.mtlx").expect("open");
    let root = doc.root_layer_id();
    assert!(
        doc.reload(layerstack_io::ReloadPolicy::PreserveDirty)
            .expect("reload")
            .layers
            .is_empty()
    );
    let changed = BANDED[0].1.replace(r#"value="8, 8""#, r#"value="2, 2""#);
    doc.storage_mut()
        .insert("looks/defs.mtlx", changed.into_bytes())
        .expect("insert");
    let report = doc
        .reload(layerstack_io::ReloadPolicy::PreserveDirty)
        .expect("reload");
    assert_eq!(report.layers, [root]);
    let usda = root_usda(&doc);
    assert!(usda.contains("(2, 2)"), "{usda}");
}

#[test]
fn inputs_carry_the_ui_attributes_openusd_translates() {
    // OpenUSD 26.11 `pxr/usd/usdMtlx/reader.cpp`: `_SetUIAttributes` gives
    // the inputs of nodes in node graphs, and node graph interface inputs,
    // `helptext`, `enum`, `uifolder` and `uiname`, then `doc`;
    // `_SetCoreUIAttributes` gives a material's inputs and every output
    // `doc` alone; `_CopyVariant` copies values only.
    let xml = r#"<materialx version="1.39">
  <nodedef name="ND_base_ramp" node="ramp_base">
    <input name="mode" type="string" value="linear" enum=" linear , smooth,,step " uifolder="Shape/Curve" uiname="Mode" helptext="How it ramps" />
    <input name="gain" type="float" value="1" uiname="Gain" doc="Base gain" />
    <output name="out" type="float" doc="The ramp" />
  </nodedef>
  <nodedef name="ND_ramp" node="ramp" inherit="ND_base_ramp">
    <input name="gain" type="float" value="1" uiname="Ramp gain" uimin="0" uimax="10" />
    <input name="bias" type="float" value="0" helptext="Offset" doc="" enumvalues="0,1" />
  </nodedef>
  <nodegraph name="NG_ramp" nodedef="ND_ramp">
    <constant name="c" type="float">
      <input name="value" type="float" value="0.5" uiname="Value" uifolder="A/B/C" helptext="ignored" doc="Constant value" enum="" />
    </constant>
    <output name="out" type="float" nodename="c" doc="Graph output" />
  </nodegraph>
  <nodegraph name="NG">
    <input name="amount" type="float" value="0.25" uiname="Amount" uifolder="Main" doc="" />
    <ramp name="r" type="float"><input name="gain" type="float" value="2" uiname="Node gain" /></ramp>
    <output name="out" type="float" nodename="r" doc="" />
  </nodegraph>
  <standard_surface name="SR" type="surfaceshader">
    <input name="base" type="float" value="0.5" uiname="Base" uifolder="Base" helptext="Help" doc="Base weight" />
    <input name="metalness" type="float" value="1" uiname="Metal" helptext="Help only" />
  </standard_surface>
  <surfacematerial name="M" type="material">
    <input name="surfaceshader" type="surfaceshader" nodename="SR" />
  </surfacematerial>
  <variantset name="looks">
    <variant name="shiny">
      <input name="base" type="float" value="0.9" uiname="Shiny" doc="Variant doc" />
    </variant>
  </variantset>
</materialx>"#;
    let (_, _, usda) = translate_and_save(xml, &MtlxOptions::default());
    let expected = [
        // Interface inputs of a functional graph: its definition's, base
        // first; the derived `uiname` replaces the base one, the base `doc`
        // stays, and an empty `doc` leaves `helptext` in place.
        r#"            float inputs:bias = 0 (
                doc = "Offset"
            )
            float inputs:gain = 1 (
                displayName = "Ramp gain"
                doc = "Base gain"
            )
            string inputs:mode = "linear" (
                allowedTokens = ["linear", "smooth", "step"]
                displayGroup = "Shape:Curve"
                displayName = "Mode"
                doc = "How it ramps"
            )
            float outputs:out (
                doc = "Graph output"
            )"#,
        // A node's input: `doc` wins over `helptext`; an empty `enum`
        // authors no `allowedTokens`.
        r#"                float inputs:value = 0.5 (
                    displayGroup = "A:B:C"
                    displayName = "Value"
                    doc = "Constant value"
                )"#,
        r#"            float inputs:amount = 0.25 (
                displayGroup = "Main"
                displayName = "Amount"
            )"#,
        // A node's outputs are documented as its definition's.
        r#"                float inputs:gain = 2 (
                    displayName = "Node gain"
                )
                float outputs:out (
                    doc = "The ramp"
                )"#,
        // A material's inputs take `doc` alone.
        r#"            float inputs:base = 0.5 (
                doc = "Base weight"
            )
            float inputs:metalness = 1
"#,
        // A variant copies values only.
        r#"        "shiny" {
            float inputs:base = 0.9
"#,
    ];
    for snippet in expected {
        assert!(usda.contains(snippet), "missing\n{snippet}\nin\n{usda}");
    }
    // An empty `doc` authors nothing, as OpenUSD's `_Attr` reads it.
    assert!(!usda.contains(r#"doc = """#), "{usda}");
}

#[test]
fn a_graph_input_without_a_value_keeps_its_definitions_default() {
    // `_NodeGraphBuilder::_AddInputCommon` reuses the input a definition
    // created and `_CopyValue` sets a value only where one is authored, so
    // a graph input carrying UI attributes alone keeps the default.
    let xml = r#"<materialx version="1.39">
  <nodedef name="ND_g" node="g">
    <input name="gain" type="float" value="0.25"/>
    <output name="out" type="float"/>
  </nodedef>
  <nodegraph name="G" nodedef="ND_g">
    <input name="gain" type="float" uiname="Gain"/>
    <constant name="c" type="float"/>
    <output name="out" type="float" nodename="c"/>
  </nodegraph>
</materialx>"#;
    let (_, _, usda) = translate_and_save(xml, &MtlxOptions::default());
    assert!(usda.contains("float inputs:gain = 0.25"), "{usda}");
    assert!(usda.contains("displayName = \"Gain\""), "{usda}");
}

#[test]
fn connected_material_inputs_carry_their_documentation() {
    // `_Context::AddShaderNode` adds every shader input to the material
    // (`_AddInputWithValue`: documentation and value) whatever binds it,
    // and `_BindNodeGraph` documents the shader input it connects
    // (`_AddInput`).
    let xml = r#"<materialx version="1.39">
  <constant name="c" type="float"><input name="value" type="float" value="0.5"/></constant>
  <standard_surface name="S" type="surfaceshader">
    <input name="base" type="float" nodename="c" doc="Base weight"/>
  </standard_surface>
  <surfacematerial name="M" type="material">
    <input name="surfaceshader" type="surfaceshader" nodename="S"/>
  </surfacematerial>
</materialx>"#;
    let (_, _, usda) = translate_and_save(xml, &MtlxOptions::default());
    let documented = usda.matches("doc = \"Base weight\"").count();
    assert_eq!(documented, 2, "{usda}");
}

#[test]
fn undeclared_namespace_prefixes_are_read_as_materialx_reads_them() {
    // `MaterialX` reads XML without namespace processing (pugixml), so
    // `<npr_test:toon_shade>` is a node of category `npr_test:toon_shade`,
    // which a definition of `node="toon_shade"` in namespace `npr_test`
    // defines (`DocumentCache::rebuild` keys definitions by qualified node;
    // OpenUSD's `_GetShaderId` names the definition found).
    let xml = r#"<materialx version="1.39">
  <nodedef name="ND_toon" node="toon_shade" namespace="npr_test">
    <input name="gain" type="float" value="1"/>
    <output name="out" type="color3"/>
  </nodedef>
  <nodegraph name="NG_toon" namespace="npr_test" nodedef="ND_toon">
    <constant name="c" type="color3"/>
    <output name="out" type="color3" nodename="c"/>
  </nodegraph>
  <npr_test:toon_shade name="toon1" type="color3" ext:note="kept">
    <input name="gain" type="float" value="0.5"/>
  </npr_test:toon_shade>
  <npr_test:toon_shade name="toon2" type="color3"/>
  <surface_unlit name="unlit" type="surfaceshader">
    <input name="emission_color" type="color3" nodename="toon1"/>
  </surface_unlit>
  <surfacematerial name="M" type="material">
    <input name="surfaceshader" type="surfaceshader" nodename="unlit"/>
  </surfacematerial>
</materialx>"#;
    let document = parse_mtlx(xml).expect("parse");
    let categories: Vec<_> = document.nodes.iter().map(|n| n.category.as_str()).collect();
    assert_eq!(
        categories,
        [
            "npr_test:toon_shade",
            "npr_test:toon_shade",
            "surface_unlit",
            "surfacematerial"
        ]
    );
    // One warning per prefix, where it first appears, as written.
    let messages: Vec<_> = document
        .diagnostics
        .iter()
        .map(|diagnostic| diagnostic.message.as_str())
        .collect();
    assert_eq!(messages.len(), 2, "{messages:?}");
    assert!(messages[0].contains("`npr_test`") && messages[0].contains("at 10:4"));
    assert!(messages[1].contains("`ext`") && messages[1].contains("at 10:51"));
    // A 1.38 document, read through the upgrade's element tree, reads the
    // same.
    let upgraded = parse_mtlx(&xml.replace("1.39", "1.38")).expect("parse");
    assert_eq!(upgraded.nodes, document.nodes);
    assert_eq!(upgraded.diagnostics, document.diagnostics);

    let (mut store, result, usda) = translate_and_save(xml, &MtlxOptions::default());
    assert_eq!(result.diagnostics.len(), 2, "{:?}", result.diagnostics);
    store.insert_layer(result.layer);
    let stage = Stage::compose(&mut store, LayerId(1), StageOptions::default());
    let view = stage.view(&store);
    assert_eq!(
        info_id(&store, &view, "/MaterialX/NodeGraphs/toon1").as_deref(),
        Some("ND_toon"),
        "{usda}"
    );

    // A document that declares its prefix keeps reading local names.
    let declared = r#"<materialx version="1.39" xmlns:npr_test="urn:example">
  <npr_test:toon_shade name="toon1" type="color3"/>
</materialx>"#;
    let document = parse_mtlx(declared).expect("parse");
    assert_eq!(document.nodes[0].category, "toon_shade");
    assert!(document.diagnostics.is_empty());

    // An undeclared `xi:include` is an include, as `MaterialX` names it.
    let include = r#"<materialx version="1.39"><xi:include href="defs.mtlx"/></materialx>"#;
    let document = parse_mtlx(include).expect("parse");
    assert_eq!(document.includes[0].href, "defs.mtlx");
    assert_eq!(document.diagnostics.len(), 1);

    // Errors after the root tag keep their columns as written.
    let error = parse_mtlx(r#"<materialx version="1.39"><p:a name="a"/><nodedef/></materialx>"#)
        .expect_err("a nodedef needs a name");
    assert_eq!((error.line, error.column), (Some(1), Some(42)), "{error}");
}

#[test]
fn nodes_find_definitions_in_their_namespace() {
    // `Node::getNodeDef` looks a category up qualified with the node's
    // namespace (its own, its graph's or the document's), then as written.
    let xml = r#"<materialx version="1.39">
  <nodedef name="ND_tint" node="tint" namespace="ns">
    <input name="in" type="color3"/>
    <output name="out" type="color3"/>
  </nodedef>
  <nodegraph name="G" namespace="ns">
    <tint name="t" type="color3"/>
    <output name="out" type="color3" nodename="t"/>
  </nodegraph>
  <nodegraph name="Plain">
    <tint name="t" type="color3"/>
    <output name="out" type="color3" nodename="t"/>
  </nodegraph>
</materialx>"#;
    let (mut store, result, usda) = translate_and_save(xml, &MtlxOptions::default());
    store.insert_layer(result.layer);
    let stage = Stage::compose(&mut store, LayerId(1), StageOptions::default());
    let view = stage.view(&store);
    assert_eq!(
        info_id(&store, &view, "/MaterialX/NodeGraphs/G/t").as_deref(),
        Some("ND_tint"),
        "{usda}"
    );
    // Outside the namespace, `tint` names no definition.
    assert_eq!(
        info_id(&store, &view, "/MaterialX/NodeGraphs/Plain/t"),
        None,
        "{usda}"
    );
}

/// A document of `elements`, with `includes`.
#[cfg(feature = "io")]
fn mtlx(includes: &[&str], elements: &str) -> String {
    let mut text =
        String::from(r#"<materialx version="1.39" xmlns:xi="http://www.w3.org/2001/XInclude">"#);
    for href in includes {
        text.push_str(&format!(r#"<xi:include href="{href}"/>"#));
    }
    text.push_str(elements);
    text.push_str("</materialx>");
    text
}

/// A top-level `<constant>` named `name` of value `value`.
#[cfg(feature = "io")]
fn constant(name: &str, value: u32) -> String {
    format!(
        r#"<constant name="{name}" type="float"><input name="value" type="float" value="{value}"/></constant>"#
    )
}

/// The value of the top-level constant `name` in `doc`.
#[cfg(feature = "io")]
fn constant_value(doc: &StageDocument<MemoryStorage>, name: &str) -> Option<f32> {
    doc.view()
        .attribute(&format!("/MaterialX/NodeGraphs/{name}.inputs:value"))
        .and_then(|a| a.value::<f32>(Time::Default))
}

#[cfg(feature = "io")]
#[test]
fn mtlx_file_format_finds_includes_as_materialx_finds_loose_files() {
    // MaterialX 1.39.5 `readFromXmlFile` (checked with its Python
    // package): an include nested in `a/first.mtlx` is looked for beside
    // `a/first.mtlx`, then beside the document, never beside the file
    // naming it.
    let root = mtlx(&["a/first.mtlx"], "");
    let first = mtlx(&["sub/second.mtlx"], "");
    let second = mtlx(&["defs.mtlx"], "");
    let defs = |value| mtlx(&[], &constant("pick", value));
    let (beside_top, beside_root, beside_own) = (defs(1), defs(2), defs(3));
    let files = |extra: &[(&'static str, &String)]| -> Vec<(&'static str, String)> {
        let mut files = vec![
            ("root.mtlx", root.clone()),
            ("a/first.mtlx", first.clone()),
            ("a/sub/second.mtlx", second.clone()),
        ];
        files.extend(extra.iter().map(|(name, text)| (*name, (*text).clone())));
        files
    };
    let open = |files: &[(&str, String)]| {
        let files: Vec<(&str, &str)> = files.iter().map(|(n, t)| (*n, t.as_str())).collect();
        (
            open_mtlx(&files, "root.mtlx"),
            read_directly(&files, "root.mtlx"),
        )
    };

    let all = files(&[
        ("a/defs.mtlx", &beside_top),
        ("defs.mtlx", &beside_root),
        ("a/sub/defs.mtlx", &beside_own),
    ]);
    let (doc, direct) = open(&all);
    let doc = doc.expect("open");
    assert_eq!(constant_value(&doc, "pick"), Some(1.0));
    assert_eq!(root_usda(&doc), direct);
    let dependencies: Vec<(Option<&str>, &str, Option<&str>)> = doc
        .external_asset_dependencies(doc.root_layer_id())
        .iter()
        .map(|d| {
            (
                d.identifier.as_deref(),
                d.asset_path.as_str(),
                d.anchor.as_deref(),
            )
        })
        .collect();
    assert_eq!(
        dependencies,
        [
            (Some("a/first.mtlx"), "a/first.mtlx", None),
            (
                Some("a/sub/second.mtlx"),
                "sub/second.mtlx",
                Some("a/first.mtlx")
            ),
            (Some("a/defs.mtlx"), "defs.mtlx", Some("a/first.mtlx")),
        ]
    );
    let (doc, _) = open(&files(&[
        ("defs.mtlx", &beside_root),
        ("a/sub/defs.mtlx", &beside_own),
    ]));
    assert_eq!(constant_value(&doc.expect("open"), "pick"), Some(2.0));
    let (error, _) = open(&files(&[("a/sub/defs.mtlx", &beside_own)]));
    let error = error.unwrap_err();
    assert_eq!(error.kind, layerstack_io::IoErrorKind::NotFound);
}

#[cfg(feature = "io")]
#[test]
fn mtlx_file_format_keeps_the_first_element_of_a_name() {
    // MaterialX 1.39.5 `importLibrary`: an include's element beats the
    // document's own of the same name, and an earlier include's a later
    // one's.
    let root = mtlx(
        &["lib.mtlx", "lib2.mtlx"],
        &format!("{}{}", constant("k", 1), constant("own", 7)),
    );
    let lib = mtlx(&[], &format!("{}{}", constant("k", 2), constant("j", 5)));
    let lib2 = mtlx(&[], &constant("j", 6));
    let files = [
        ("root.mtlx", root.as_str()),
        ("lib.mtlx", lib.as_str()),
        ("lib2.mtlx", lib2.as_str()),
    ];
    let doc = open_mtlx(&files, "root.mtlx").expect("open");
    assert_eq!(constant_value(&doc, "k"), Some(2.0));
    assert_eq!(constant_value(&doc, "j"), Some(5.0));
    assert_eq!(constant_value(&doc, "own"), Some(7.0));
    assert_eq!(root_usda(&doc), read_directly(&files, "root.mtlx"));
}

#[cfg(feature = "io")]
#[test]
fn mtlx_file_format_keeps_included_filenames_as_written() {
    // `usdMtlx` flattens filenames with no search path
    // (`mx::flattenFilenames`), which applies only the active
    // `fileprefix`: a relative filename is not rebased onto the included
    // file's directory. MaterialX 1.39.5 gives an included element the
    // included document's `fileprefix`, else the including document's.
    let image = |name: &str| {
        format!(
            r#"<image name="{name}" type="color3"><input name="file" type="filename" value="./albedo.png"/></image>"#
        )
    };
    let root = r#"<materialx version="1.39" fileprefix="root/" xmlns:xi="http://www.w3.org/2001/XInclude"><xi:include href="sub/plain.mtlx"/><xi:include href="sub/prefixed.mtlx"/></materialx>"#;
    let plain = mtlx(&[], &image("plain"));
    let prefixed = format!(
        r#"<materialx version="1.39" fileprefix="tex/">{}</materialx>"#,
        image("prefixed")
    );
    let files = [
        ("root.mtlx", root),
        ("sub/plain.mtlx", plain.as_str()),
        ("sub/prefixed.mtlx", prefixed.as_str()),
    ];
    let doc = open_mtlx(&files, "root.mtlx").expect("open");
    let usda = root_usda(&doc);
    assert!(
        usda.contains("asset inputs:file = @root/./albedo.png@"),
        "{usda}"
    );
    assert!(
        usda.contains("asset inputs:file = @tex/./albedo.png@"),
        "{usda}"
    );
    assert!(!usda.contains("sub/"), "{usda}");
}

#[cfg(feature = "io")]
#[test]
fn mtlx_file_format_writes_includes_back_and_leaves_out_what_they_bring() {
    use layerstack::{EditTarget, Transaction};
    let mut doc = open_mtlx(BANDED, "looks/looks.mtlx").expect("open");
    let root = doc.root_layer_id();
    let scale = doc
        .store()
        .property_path("/MaterialX/Materials/M.inputs:scale");
    let mut edit = Transaction::new();
    edit.set_default(
        EditTarget::for_layer(root).property(scale),
        Value::Vec2f([3.0, 3.0]),
    );
    doc.apply(&edit).expect("edit");
    let edited = root_usda(&doc);
    assert_eq!(doc.save().expect("save").saved, [root]);
    let written = layerstack_io::Storage::read(doc.storage(), "looks/looks.mtlx").expect("written");
    let written = String::from_utf8(written).expect("utf-8");
    assert!(
        written.contains(r#"<xi:include href="./defs.mtlx" />"#),
        "{written}"
    );
    assert!(!written.contains("NG_banded_surface"), "{written}");
    assert!(!written.contains("ND_UsdPreviewSurface"), "{written}");
    // Read again, it is the layer that was saved.
    let mut storage = MemoryStorage::new();
    for (name, text) in BANDED {
        storage
            .insert(name, text.as_bytes().to_vec())
            .expect("insert");
    }
    storage
        .insert("looks/looks.mtlx", written.into_bytes())
        .expect("insert");
    let mut open = OpenOptions::default();
    open.loading.formats = FileFormats::default()
        .with(Arc::new(MtlxFileFormat::new()))
        .expect("register mtlx");
    let reread = StageDocument::open(storage, "looks/looks.mtlx", open).expect("reopen");
    assert_eq!(root_usda(&reread), edited);

    // What an include brought in is the included file's to change.
    let included = doc
        .store()
        .property_path("/MaterialX/NodeGraphs/ND_banded_surface.inputs:scale");
    let mut edit = Transaction::new();
    edit.set_default(
        EditTarget::for_layer(root).property(included),
        Value::Vec2f([1.0, 1.0]),
    );
    doc.apply(&edit).expect("edit");
    let error = doc.save().unwrap_err();
    let error = &error.failures[0].error;
    assert_eq!(error.kind, layerstack_io::IoErrorKind::Rejected);
    assert_eq!(
        error.message,
        "cannot write `looks/looks.mtlx`: `/MaterialX/NodeGraphs/ND_banded_surface` comes \
         from an include, and was changed; change the included file"
    );
    assert!(doc.is_dirty(root));
}
