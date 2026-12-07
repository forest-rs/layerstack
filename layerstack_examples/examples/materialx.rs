// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Loads `MaterialX` (`.mtlx`) files directly into a USD stage through
//! `layerstack_mtlx::MtlxFileFormat`, composes an `<xi:include>` library and a
//! USDA parameter override, and inspects the resolved `UsdShade` network and
//! external texture dependencies.
//!
//! Run with `cargo run -p layerstack_examples --example materialx`.

use std::sync::Arc;

use layerstack::{InMemoryStore, LayerId, Time, Value};
use layerstack_io::{FileFormats, MemoryStorage, OpenOptions, StageDocument};
use layerstack_mtlx::{MtlxFileFormat, MtlxOptions, read_mtlx};
use layerstack_schemas::{
    Scene,
    usd_mtlx::MaterialXConfigApi,
    usd_shade::{Material, Shader},
};

const TEXTURES_MTLX: &str = r#"<?xml version="1.0"?>
<materialx version="1.39" colorspace="lin_rec709">
  <nodegraph name="NG_car_paint" fileprefix="textures/car_paint/">
    <input name="uv_scale" type="vector2" value="2.0, 2.0" />
    <tiledimage name="img_albedo" type="color3">
      <input name="file" type="filename" value="albedo.exr" colorspace="srgb_texture" />
      <input name="uvtiling" type="vector2" interfacename="uv_scale" />
    </tiledimage>
    <tiledimage name="img_rough" type="float">
      <input name="file" type="filename" value="roughness.exr" />
      <input name="uvtiling" type="vector2" interfacename="uv_scale" />
    </tiledimage>
    <multiply name="tinted_albedo" type="color3">
      <input name="in1" type="color3" nodename="img_albedo" />
      <input name="in2" type="float" value="0.9" />
    </multiply>
    <output name="out_color" type="color3" nodename="tinted_albedo" />
    <output name="out_rough" type="float" nodename="img_rough" />
  </nodegraph>
</materialx>
"#;

const CAR_PAINT_MTLX: &str = r#"<?xml version="1.0"?>
<materialx version="1.39" cms="ocio" colorspace="lin_rec709" xmlns:xi="http://www.w3.org/2001/XInclude">
  <xi:include href="./shared_textures.mtlx" />
  <open_pbr_surface name="SR_car_paint" type="surfaceshader">
    <input name="base_color" type="color3" nodegraph="NG_car_paint" output="out_color" />
    <input name="specular_roughness" type="float" nodegraph="NG_car_paint" output="out_rough" />
    <input name="base_metalness" type="float" value="0.85" />
    <input name="coat_weight" type="float" value="0.5" />
  </open_pbr_surface>
  <surfacematerial name="M_car_paint" type="material">
    <input name="surfaceshader" type="surfaceshader" nodename="SR_car_paint" />
  </surfacematerial>
</materialx>
"#;

const SCENE_USDA: &str = r#"#usda 1.0
(
    defaultPrim = "World"
)

def Xform "World" {
    def Scope "Looks" (
        prepend references = @./car_paint.mtlx@
    ) {
        over "Materials" {
            over "M_car_paint" {
                # USD overrides the MaterialX interface input without editing the .mtlx file.
                float inputs:coat_weight = 1.0
            }
        }
    }

    def Cube "Hood" (
        prepend apiSchemas = ["MaterialBindingAPI"]
    ) {
        rel material:binding = </World/Looks/Materials/M_car_paint>
    }
}
"#;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    // 1. Inspect external dependencies declared in the MaterialX assets.
    let scratch = InMemoryStore::default();
    let tex_read = read_mtlx(
        TEXTURES_MTLX,
        LayerId(1),
        scratch.tokens(),
        scratch.paths(),
        &MtlxOptions::default(),
    )?;
    assert_eq!(
        tex_read.dependencies.assets,
        vec![
            "textures/car_paint/albedo.exr",
            "textures/car_paint/roughness.exr",
        ],
        "expected fileprefix-resolved texture dependencies"
    );

    // 2. Register `MtlxFileFormat` and open a USD stage referencing `.mtlx`
    //    (which in turn sublayers `./shared_textures.mtlx` via `<xi:include>`).
    let mut storage = MemoryStorage::new();
    storage.insert("shared_textures.mtlx", TEXTURES_MTLX.as_bytes().to_vec())?;
    storage.insert("car_paint.mtlx", CAR_PAINT_MTLX.as_bytes().to_vec())?;
    storage.insert("scene.usda", SCENE_USDA.as_bytes().to_vec())?;

    let mut open = OpenOptions::default();
    open.loading.formats = FileFormats::default().with(Arc::new(MtlxFileFormat::new()))?;

    let doc =
        StageDocument::open_with_schemas(storage, "scene.usda", layerstack_schemas::openusd, open)?;

    // 3. Query the composed stage using OpenUSD `UsdShade` and `MaterialXConfigAPI` views.
    let view = doc.view();
    let scene = Scene::new(doc.stage().stage(), doc.store());

    let binding = view
        .relationship("/World/Hood.material:binding")
        .expect("Hood has material:binding")
        .targets();
    assert_eq!(binding.len(), 1, "expected one bound material");
    let material_path = binding[0].display(doc.store().paths(), doc.store().tokens());
    assert_eq!(
        material_path, "/World/Looks/Materials/M_car_paint",
        "expected Hood to bind to M_car_paint"
    );

    let config = MaterialXConfigApi::get(&scene, material_path.as_str())
        .expect("MaterialXConfigAPI applied to Material");
    assert_eq!(
        config.config_mtlx_version().as_deref(),
        Some("1.39"),
        "expected MaterialX version 1.39 on Material"
    );

    let mat = Material::get(&scene, material_path.as_str()).expect("UsdShade Material");
    let surface = mat.compute_surface_source(&["mtlx"]);
    let shader_path = surface.shader.expect("resolved mtlx surface shader");
    let shader = Shader::get(&scene, shader_path).expect("UsdShade Shader");
    let shader_id = shader.node_def_api().shader_id().expect("shader info:id");
    assert_eq!(
        shader_id, "ND_open_pbr_surface_surfaceshader",
        "expected OpenPBR surface shader info:id"
    );

    // MaterialX authored coat_weight = 0.5; the referencing USDA overrode it to 1.0.
    let metalness = view
        .attribute("/World/Looks/Materials/M_car_paint.inputs:base_metalness")
        .and_then(|a| a.value::<f32>(Time::Default))
        .expect("base_metalness from .mtlx");
    let coat_weight = view
        .attribute("/World/Looks/Materials/M_car_paint.inputs:coat_weight")
        .and_then(|a| a.value::<f32>(Time::Default))
        .expect("coat_weight overridden by .usda");
    assert_eq!(metalness, 0.85, "unmodified MaterialX input preserved");
    assert_eq!(coat_weight, 1.0, "USD override wins over MaterialX value");

    // Verify the NodeGraph texture asset composed across `<xi:include>` and the USD reference.
    let albedo_file = view
        .attribute("/World/Looks/NodeGraphs/NG_car_paint/img_albedo.inputs:file")
        .and_then(|a| {
            a.read(Time::Default, |v| match v {
                Value::Asset(path) => Some(path.clone()),
                _ => None,
            })
        })
        .map(|r| r.value)
        .expect("albedo asset path");
    assert_eq!(
        albedo_file.as_ref(),
        "textures/car_paint/albedo.exr",
        "expected fileprefix-resolved albedo asset path"
    );

    println!(
        "Loaded {} layers through MtlxFileFormat:",
        doc.load_report().layers.len()
    );
    println!(
        "  Bound material : {material_path} (MaterialX {})",
        config.config_mtlx_version().unwrap_or_default()
    );
    println!(
        "  Surface shader : {} ({shader_id})",
        doc.store()
            .paths()
            .display(shader_path, doc.store().tokens())
    );
    println!(
        "  Parameters     : base_metalness = {metalness}, coat_weight = {coat_weight} (USDA override)"
    );
    println!("  Albedo texture : {albedo_file}");
    println!("  Dependencies   : {:?}", tex_read.dependencies.assets);

    Ok(())
}
