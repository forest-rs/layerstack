// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Exercise inherited binding and terminal resolution through the command.

#![cfg(not(target_family = "wasm"))]

use std::process::Command;

#[test]
fn inherited_binding_points_to_the_relationship_and_terminal_source() {
    let run = |path| {
        Command::new(env!("CARGO_BIN_EXE_layerstack"))
            .args([
                "material",
                "--json",
                "--purpose",
                "preview",
                "tests/scenes/binding.usda",
                path,
            ])
            .current_dir(env!("CARGO_MANIFEST_DIR"))
            .output()
            .unwrap()
    };
    let result = run("/World/Mesh");
    assert!(result.status.success(), "{result:?}");
    let text = String::from_utf8(result.stdout).unwrap();
    assert!(
        text.contains(r#""relationship":"/World.material:binding""#),
        "{text}"
    );
    assert!(text.contains(r#""kind":"surfaceShader","prim":"/Looks/Paint/Surface""#));
    assert!(text.contains(
        r#""from":"/Looks/Paint.outputs:surface","to":"/Looks/Paint/Surface.outputs:surface""#
    ));
    let unbound = run("/Looks");
    assert!(unbound.status.success());
    assert!(
        String::from_utf8(unbound.stdout)
            .unwrap()
            .contains(r#""kind":"unbound""#)
    );
    assert_eq!(run("/Missing").status.code(), Some(2));
    let invalid = run("not/a/path");
    assert_eq!(invalid.status.code(), Some(2), "{invalid:?}");
    let invalid_out = String::from_utf8(invalid.stdout).unwrap();
    assert!(
        invalid_out.contains(r#""code":"invalid_path""#),
        "{invalid_out}"
    );
}

#[test]
fn mtlx_files_work_with_inspect_and_material_commands() {
    let dir = std::env::temp_dir().join(format!("layerstack-cli-mtlx-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("paint.mtlx"),
        r#"<?xml version="1.0"?>
<materialx version="1.39">
  <open_pbr_surface name="SR_paint" type="surfaceshader">
    <input name="base_metalness" type="float" value="0.75" />
  </open_pbr_surface>
  <surfacematerial name="M_paint" type="material">
    <input name="surfaceshader" type="surfaceshader" nodename="SR_paint" />
  </surfacematerial>
</materialx>"#,
    )
    .unwrap();
    std::fs::write(
        dir.join("scene.usda"),
        r#"#usda 1.0
def Xform "World" {
    def Scope "Looks" (
        prepend references = @./paint.mtlx@
    ) {}
    def Cube "Body" (
        prepend apiSchemas = ["MaterialBindingAPI"]
    ) {
        rel material:binding = </World/Looks/Materials/M_paint>
    }
}
"#,
    )
    .unwrap();

    // Direct `.mtlx` inspection.
    let inspect = Command::new(env!("CARGO_BIN_EXE_layerstack"))
        .args(["inspect", "--json", "paint.mtlx", "/MaterialX/Materials"])
        .current_dir(&dir)
        .output()
        .unwrap();
    assert!(inspect.status.success(), "{inspect:?}");
    let inspect_out = String::from_utf8(inspect.stdout).unwrap();
    assert!(
        inspect_out.contains("/MaterialX/Materials/M_paint"),
        "expected Material prim in direct .mtlx inspect:\n{inspect_out}"
    );

    // Tracing a bound MaterialX shader referenced from `.usda`.
    let material = Command::new(env!("CARGO_BIN_EXE_layerstack"))
        .args([
            "material",
            "--json",
            "--context",
            "mtlx",
            "scene.usda",
            "/World/Body",
        ])
        .current_dir(&dir)
        .output()
        .unwrap();
    assert!(material.status.success(), "{material:?}");
    let mat_out = String::from_utf8(material.stdout).unwrap();
    assert!(
        mat_out.contains("/World/Looks/Materials/M_paint/SR_paint"),
        "expected resolved MaterialX surface shader:\n{mat_out}"
    );

    std::fs::remove_dir_all(dir).unwrap();
}
