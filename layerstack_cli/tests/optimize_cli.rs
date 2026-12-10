// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Optimize composed meshes and verify the resulting on-disk edits.

#![cfg(not(target_family = "wasm"))]

use layerstack::{InMemoryStore, StageOptions, Time, TypedArray, Value};
use layerstack_io::{Filesystem, OpenOptions, StageDocument};
use layerstack_schemas::{Scene, primvar::Primvar, usd_geom::Mesh};
use std::{
    fs,
    path::PathBuf,
    process::{Command, Output},
    sync::atomic::{AtomicUsize, Ordering},
};

const FOLD: &str = r#"#usda 1.0
def Mesh "Source"
{
    uniform token subdivisionScheme = "none"
    point3f[] points = [(0, 0, 0), (1, 0, 0), (0, 1, 0), (0, 0, 1)]
    int[] faceVertexCounts = [3, 3]
    int[] faceVertexIndices = [0, 1, 2, 1, 0, 3]
    normal3f[] primvars:normals = [(1, 0, 0)] (
        interpolation = "vertex"
    )
    int[] primvars:normals:indices = [0, 0, 0, 0]
}
"#;

struct Fixture(PathBuf);

impl Fixture {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "layerstack-optimize-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed),
        ));
        fs::create_dir(&dir).unwrap();
        Self(dir)
    }

    fn write(&self, file: &str, text: &str) {
        fs::write(self.0.join(file), text).unwrap();
    }

    fn run(&self, args: &[&str]) -> Output {
        self.optimize("normals", args)
    }

    fn optimize(&self, operation: &str, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_layerstack"))
            .args(["optimize", operation, "--json"])
            .args(args)
            .current_dir(&self.0)
            .output()
            .unwrap()
    }

    fn open(&self, root: &str, session: Option<&str>) -> StageDocument<Filesystem> {
        let store = InMemoryStore::default();
        let registry = layerstack_schemas::openusd(store.tokens());
        let fs = Filesystem::new(&self.0, []).unwrap();
        let open = OpenOptions {
            stage: StageOptions {
                schemas: Some(registry.into()),
                ..StageOptions::default()
            },
            store: Some(store),
            session_layer: session.map(str::to_owned),
            ..OpenOptions::default()
        };
        StageDocument::open(fs, root, open).unwrap()
    }

    fn normals(&self, root: &str, session: Option<&str>, path: &str) -> Vec<[f32; 3]> {
        let doc = self.open(root, session);
        let scene = Scene::new(doc.stage().stage(), doc.store());
        let id = doc.store().path(path);
        let normals = Primvar::new(&scene, id, "normals").unwrap();
        assert_eq!(
            normals.interpolation(),
            "faceVarying",
            "normals must be per corner"
        );
        assert_eq!(normals.element_size(), 1, "one vector per face corner");
        assert!(
            !normals.is_indexed(),
            "the stronger layer blocks the original indices"
        );
        let Some(Value::TypedArray(TypedArray::Vec3f(got))) = normals.value(Time::Default).unwrap()
        else {
            panic!("expected a normal array");
        };
        got.as_ref().clone()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn writes_and_verifies_overlay_in_stage_namespace() {
    let fixture = Fixture::new();
    fixture.write("source.usda", FOLD);
    let root = "#usda 1.0\ndef \"Fold\" ( references = @./source.usda@</Source> ) {}\n";
    fixture.write("stage.usda", root);
    let result = fixture.run(&[
        "stage.usda",
        "--prim",
        "/Fold",
        "--out",
        "normals.usdc",
        "--sharp-angle",
        "120",
    ]);
    assert!(result.status.success(), "{result:?}");
    let report = String::from_utf8(result.stdout).unwrap();
    for piece in [
        r#""path":"/Fold""#,
        r#""corners":"6""#,
        r#""mode":"overlay""#,
        r#""verify_ns":"#,
    ] {
        assert!(report.contains(piece), "{report}");
    }
    let normals = fixture.normals("stage.usda", Some("normals.usdc"), "/Fold");
    assert_eq!(normals.len(), 6);
    assert!((normals[0][1] - core::f32::consts::FRAC_1_SQRT_2).abs() < 1e-6);
    assert_eq!(normals[2], [0., 0., 1.]);
    assert_eq!(normals[5], [0., 1., 0.]);
    assert_eq!(
        fs::read_to_string(fixture.0.join("stage.usda")).unwrap(),
        root
    );
    assert_eq!(
        fs::read_to_string(fixture.0.join("source.usda")).unwrap(),
        FOLD
    );
}

#[test]
fn dry_run_and_overlay_preserve_input_and_respect_winding_and_hard_edges() {
    let fixture = Fixture::new();
    let left = FOLD.replace(
        "uniform token subdivisionScheme",
        "uniform token orientation = \"leftHanded\"\n    uniform token subdivisionScheme",
    );
    fixture.write("fold.usda", &left);
    let dry_run = fixture.run(&["--dry-run", "--prim", "/Source", "fold.usda"]);
    assert!(dry_run.status.success(), "{dry_run:?}");
    assert_eq!(
        fs::read_to_string(fixture.0.join("fold.usda")).unwrap(),
        left
    );
    let result = fixture.run(&["--out", "normals.usda", "--prim", "/Source", "fold.usda"]);
    assert!(result.status.success(), "{result:?}");
    let normals = fixture.normals("fold.usda", Some("normals.usda"), "/Source");
    let in_place = fixture.run(&["--in-place", "--prim", "/Source", "fold.usda"]);
    assert_eq!(in_place.status.code(), Some(2), "{in_place:?}");
    assert_eq!(
        fs::read_to_string(fixture.0.join("fold.usda")).unwrap(),
        left
    );
    assert_eq!(normals[..3], [[0., 0., -1.]; 3]);
    assert_eq!(normals[3..], [[0., -1., 0.]; 3]);
}

#[test]
fn preserves_crease_and_hole_boundaries() {
    let fixture = Fixture::new();
    let mut mesh = FOLD.replace(
        "int[] faceVertexIndices",
        "int[] creaseIndices = [0, 1]\n    int[] creaseLengths = [2]\n    float[] creaseSharpnesses = [1]\n    int[] faceVertexIndices",
    );
    for mode in ["crease", "hole"] {
        fixture.write("fold.usda", &mesh);
        let output = format!("{mode}.usda");
        let result = fixture.run(&[
            "--out",
            &output,
            "--sharp-angle",
            "120",
            "--prim",
            "/Source",
            "fold.usda",
        ]);
        assert!(result.status.success(), "{mode}: {result:?}");
        let normals = fixture.normals("fold.usda", Some(&output), "/Source");
        assert_eq!(normals[..3], [[0., 0., 1.]; 3]);
        assert_eq!(normals[3..], [[0., 1., 0.]; 3]);
        mesh = FOLD.replace(
            "int[] faceVertexIndices",
            "int[] holeIndices = [0]\n    int[] faceVertexIndices",
        );
    }
}

#[test]
fn refuses_unsafe_output_and_unsupported_inputs_before_io() {
    let fixture = Fixture::new();
    fixture.write("fold.usda", FOLD);
    let cases = [
        (FOLD.to_owned(), "fold.usda", "output_is_source"),
        (FOLD.replace("    int[] faceVertexCounts", "    point3f[] points.timeSamples = { 1: [(0, 0, 0), (1, 0, 0), (0, 1, 0), (0, 0, 1)] }\n    int[] faceVertexCounts"), "normals.usda", "animated_mesh"),
        (FOLD.replace("\"none\"", "\"catmullClark\""), "normals.usda", "unsupported_mesh"),
        (FOLD.replace("[3, 3]", "[3, 3, 3]").replace("[0, 1, 2, 1, 0, 3]", "[0, 1, 2, 1, 0, 3, 0, 1, 3]"), "normals.usda", "normal_generation"),
    ];
    for (scene, output, code) in cases {
        fixture.write("fold.usda", &scene);
        let result = fixture.run(&["--out", output, "--prim", "/Source", "fold.usda"]);
        assert_eq!(result.status.code(), Some(2), "{result:?}");
        let report = String::from_utf8(result.stdout).unwrap();
        assert!(report.contains(&format!(r#""code":"{code}""#)), "{report}");
        assert!(!fixture.0.join("normals.usda").exists());
        assert_eq!(
            fs::read_to_string(fixture.0.join("fold.usda")).unwrap(),
            scene
        );
    }
}

#[test]
fn preserves_previous_optimizer_output() {
    let fixture = Fixture::new();
    fixture.write("fold.usda", FOLD);
    let args = ["--out", "overlay.usda", "--prim", "/Source", "fold.usda"];
    let normals = fixture.run(&args);
    assert!(normals.status.success(), "{normals:?}");
    let path = fixture.0.join("overlay.usda");
    let previous = fs::read(&path).unwrap();

    for operation in ["normals", "compute-extents"] {
        let result = fixture.optimize(operation, &args);
        assert_eq!(result.status.code(), Some(2), "{result:?}");
        let report = String::from_utf8(result.stdout).unwrap();
        assert!(report.contains(r#""code":"output_exists""#), "{report}");
        assert_eq!(fs::read(&path).unwrap(), previous);
    }
}

#[test]
fn uses_interior_angles_at_concave_corners() {
    let fixture = Fixture::new();
    fixture.write(
        "fold.usda",
        r#"#usda 1.0
def Mesh "Fold" {
    uniform token subdivisionScheme = "none"
    point3f[] points = [(0,0,0), (2,0,0), (2,1,0), (1,1,0), (1,2,0), (0,2,0), (2,1,1), (1,1,1)]
    int[] faceVertexCounts = [6, 4]
    int[] faceVertexIndices = [0, 1, 2, 3, 4, 5, 3, 2, 6, 7]
}
"#,
    );
    // The reflex corner contributes 270° from the area-3 L-shaped face
    // and 90° from the area-1 quad. The faces have normals +Z and -Y.
    for (weighting, z_weight) in [(Some("angle"), 3.0_f32), (None, 9.0)] {
        let output = format!("{}.usda", weighting.unwrap_or("default"));
        let mut args = vec![
            "--out",
            &output,
            "--sharp-angle",
            "120",
            "--prim",
            "/Fold",
            "fold.usda",
        ];
        if let Some(weighting) = weighting {
            args.extend(["--weighting", weighting]);
        }
        let result = fixture.run(&args);
        assert!(result.status.success(), "{result:?}");
        let normals = fixture.normals("fold.usda", Some(&output), "/Fold");
        let length = (1.0 + z_weight * z_weight).sqrt();
        let expected = [0.0, -1.0 / length, z_weight / length];
        for corner in [3, 6] {
            for (actual, expected) in normals[corner].into_iter().zip(expected) {
                assert!(
                    (actual - expected).abs() < 1.0e-6,
                    "{weighting:?}, corner {corner}: {actual} != {expected}"
                );
            }
        }
    }
}

#[test]
fn compute_extents_overrides_stale_bounds_in_the_composed_namespace() {
    let fixture = Fixture::new();
    let source = r#"#usda 1.0
def Mesh "Source"
{
    point3f[] points = [(-2, 1, 0), (1, 0, 0), (0, 5, 4)]
    float3[] extent = [(0, 0, 0), (0, 0, 0)]
}
"#;
    let root = r#"#usda 1.0
def "Fold" ( references = @./source.usda@</Source> )
{
    double3 xformOp:translate = (100, 0, 0)
    uniform token[] xformOpOrder = ["xformOp:translate"]
}
"#;
    fixture.write("source.usda", source);
    fixture.write("stage.usda", root);

    let preview = fixture.optimize(
        "compute-extents",
        &[
            "stage.usda",
            "--prim",
            "/Fold",
            "--prim",
            "/Fold",
            "--dry-run",
        ],
    );
    let report = String::from_utf8(preview.stdout).unwrap();
    assert!(preview.status.success(), "{report}");
    assert!(report.contains(r#""mesh_count":"1""#), "{report}");
    assert!(report.contains(r#""min":"[-2.0, 0.0, 0.0]""#), "{report}");
    assert!(report.contains(r#""max":"[1.0, 5.0, 4.0]""#), "{report}");
    assert_eq!(fs::read_dir(&fixture.0).unwrap().count(), 2);

    let saved = fixture.optimize(
        "compute-extents",
        &["stage.usda", "--prim", "/Fold", "--out", "extent.usdc"],
    );
    assert!(
        saved.status.success(),
        "{}",
        String::from_utf8_lossy(&saved.stdout)
    );
    for (session, expected) in [
        (None, [[0.0; 3]; 2]),
        (Some("extent.usdc"), [[-2.0, 0.0, 0.0], [1.0, 5.0, 4.0]]),
    ] {
        let doc = fixture.open("stage.usda", session);
        let scene = Scene::new(doc.stage().stage(), doc.store());
        let mesh = Mesh::get(&scene, doc.store().path("/Fold")).unwrap();
        assert_eq!(mesh.extent().unwrap().as_slice(), expected);
    }
    assert_eq!(
        fs::read_to_string(fixture.0.join("stage.usda")).unwrap(),
        root
    );
    assert_eq!(
        fs::read_to_string(fixture.0.join("source.usda")).unwrap(),
        source
    );
}

#[test]
fn compute_extents_refuses_animated_bounds_and_mesh_hierarchies() {
    let fixture = Fixture::new();
    fixture.write(
        "stage.usda",
        r#"#usda 1.0
def Mesh "Valid"
{
    point3f[] points = [(0, 0, 0), (1, 1, 1)]
}
def Mesh "AnimatedPoints"
{
    point3f[] points.timeSamples = { 1: [(1, 1, 1)] }
}
def Mesh "AnimatedExtent"
{
    point3f[] points = [(0, 0, 0), (1, 1, 1)]
    float3[] extent.timeSamples = { 1: [(0, 0, 0), (1, 1, 1)] }
}
def Mesh "Parent"
{
    point3f[] points = [(0, 0, 0), (1, 1, 1)]
    def Cube "Child" {}
}
def Mesh "Nonfinite"
{
    point3f[] points = [(nan, 0, 0)]
}
"#,
    );
    for (path, code) in [
        ("/AnimatedPoints", "animated_mesh"),
        ("/AnimatedExtent", "animated_mesh"),
        ("/Parent", "mesh_has_children"),
        ("/Nonfinite", "invalid_points"),
    ] {
        let result = fixture.optimize(
            "compute-extents",
            &[
                "stage.usda",
                "--prim",
                "/Valid",
                "--prim",
                path,
                "--out",
                "extent.usda",
            ],
        );
        let report = String::from_utf8(result.stdout).unwrap();
        assert_eq!(result.status.code(), Some(2), "{report}");
        assert!(report.contains(&format!(r#""code":"{code}""#)), "{report}");
        assert!(report.contains(path), "{report}");
        assert!(!fixture.0.join("extent.usda").exists());
    }
}

#[test]
fn count_vertices_samples_and_filters_composed_mesh_occurrences() {
    let fixture = Fixture::new();
    fixture.write(
        "stage.usda",
        r#"#usda 1.0
def Xform "Source"
{
    def Mesh "Animated"
    {
        point3f[] points.timeSamples = { 1: [(0, 0, 0), (1, 1, 1), (2, 2, 2)] }
    }
    def Mesh "Static"
    {
        point3f[] points = [(0, 0, 0), (1, 1, 1)]
    }
    def Mesh "Inactive" ( active = false )
    {
        point3f[] points = [(0, 0, 0)]
    }
}
def "Instance" (
    references = </Source>
    instanceable = true
) {}
"#,
    );
    let result = fixture.optimize(
        "count-vertices",
        &["stage.usda", "--time", "1", "--min-vertices", "3"],
    );
    let report = String::from_utf8(result.stdout).unwrap();
    assert!(result.status.success(), "{report}");
    assert!(
        report.contains(r#""path":"/Source/Animated","vertices":"3""#),
        "{report}"
    );
    assert!(
        report.contains(r#""path":"/Instance/Animated","vertices":"3""#),
        "{report}"
    );
    assert!(!report.contains("/Static"), "{report}");
    assert!(!report.contains("/Inactive"), "{report}");
    assert!(report.contains(r#""mesh_count":"4""#), "{report}");
    assert!(report.contains(r#""reported_mesh_count":"2""#), "{report}");
    assert!(report.contains(r#""total_vertices":"10""#), "{report}");

    let result = fixture.optimize("count-vertices", &["stage.usda", "--root", "/Instance"]);
    let report = String::from_utf8(result.stdout).unwrap();
    assert!(result.status.success(), "{report}");
    let largest = report
        .find(r#""path":"/Instance/Static","vertices":"2""#)
        .unwrap();
    let smallest = report
        .find(r#""path":"/Instance/Animated","vertices":"0""#)
        .unwrap();
    assert!(largest < smallest, "{report}");
    assert!(report.contains(r#""total_vertices":"2""#), "{report}");
    assert_eq!(fs::read_dir(&fixture.0).unwrap().count(), 1);
}
