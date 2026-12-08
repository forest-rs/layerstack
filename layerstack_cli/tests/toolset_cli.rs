// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Drive the commands through the installed binary and reopen their outputs.

#![cfg(not(target_family = "wasm"))]

use std::{
    fs,
    path::PathBuf,
    process::{Command, Output},
    sync::atomic::{AtomicU64, Ordering},
};

use layerstack_io::usdz::{PackageFile, write_usdz};

struct Fixture(PathBuf);

impl Fixture {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
            .join(format!("cli-toolset-{}-{id}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        Self(dir)
    }

    fn write(&self, file: &str, text: &str) {
        fs::write(self.0.join(file), text).unwrap();
    }

    fn run(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_layerstack"))
            .args(args)
            .current_dir(&self.0)
            .output()
            .unwrap()
    }

    fn expect(&self, args: &[&str], status: i32) -> String {
        let output = self.run(args);
        assert_eq!(
            output.status.code(),
            Some(status),
            "{args:?}: stdout={} stderr={}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr),
        );
        String::from_utf8(output.stdout).unwrap()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn cat_has_distinct_layer_stack_and_stage_modes() {
    let files = Fixture::new();
    files.write(
        "root.usda",
        r#"#usda 1.0
(subLayers = [@./sub.usda@])
def Xform "World" (
    prepend references = @./ref.usda@</Referenced>
) {}
"#,
    );
    files.write("sub.usda", "#usda 1.0\ndef Scope \"FromSub\" {}\n");
    files.write(
        "ref.usda",
        "#usda 1.0\ndef Xform \"Referenced\" {\n def Scope \"FromRef\" {}\n}\n",
    );

    let authored = files.expect(&["cat", "root.usda"], 0);
    assert!(
        authored.contains("subLayers") && !authored.contains("FromSub"),
        "{authored}"
    );
    let composed = files.expect(&["cat", "--flatten", "root.usda"], 0);
    assert!(
        composed.contains("FromRef") && composed.contains("FromSub"),
        "{composed}"
    );

    // AOUSD Core §10.3.1. Non-sublayer arcs survive even when their target is absent.
    fs::remove_file(files.0.join("ref.usda")).unwrap();
    let stack = files.expect(&["cat", "--flatten-layer-stack", "root.usda"], 0);
    assert!(
        stack.contains("FromSub") && stack.contains("ref.usda@</Referenced>"),
        "{stack}"
    );
    assert!(!stack.contains("subLayers"), "{stack}");
    files.expect(&["cat", "--flatten", "root.usda"], 2);
    fs::remove_file(files.0.join("sub.usda")).unwrap();
    let missing = files.run(&["cat", "--flatten-layer-stack", "root.usda"]);
    assert_eq!(missing.status.code(), Some(2), "{missing:?}");
    assert!(
        String::from_utf8_lossy(&missing.stderr).contains("sublayer ./sub.usda"),
        "{missing:?}"
    );
}

#[test]
fn cat_flattens_a_package_layer_stack_without_following_references() {
    let files = Fixture::new();
    let package = write_usdz(&[
        PackageFile::new(
            "scene/root.usda",
            br#"#usda 1.0
(subLayers = [@./subdir/sub.usda@])
def Xform "World" (
    prepend references = @./absent.usda@</World>
) {}
"#,
        ),
        PackageFile::new(
            "scene/subdir/sub.usda",
            b"#usda 1.0\ndef Scope \"Packaged\" {\n asset source = @textures/pixel.png@\n}\n",
        ),
        PackageFile::new("scene/textures/pixel.png", b"opaque bytes"),
    ])
    .unwrap();
    fs::write(files.0.join("scene.usdz"), package).unwrap();
    let stack = files.expect(&["cat", "--flatten-layer-stack", "scene.usdz"], 0);
    assert!(
        stack.contains("scene.usdz[scene/textures/pixel.png]@"),
        "{stack}"
    );
    assert!(
        stack.contains("Packaged") && stack.contains("scene.usdz[scene/absent.usda]@"),
        "{stack}"
    );
}

#[test]
fn cat_converts_native_formats_and_refuses_invalid_output() {
    let files = Fixture::new();
    files.write(
        "mesh.usda",
        r#"#usda 1.0
def Mesh "Mesh" {
    point3f[] points = [(0,0,0), (1,0,0), (1,1,0), (0,1,0)]
}
"#,
    );
    files.expect(&["cat", "-o", "mesh.usdc", "mesh.usda"], 0);
    assert!(
        fs::read(files.0.join("mesh.usdc"))
            .unwrap()
            .starts_with(b"PXR-USDC"),
        "binary crate header"
    );
    let roundtrip = files.expect(&["cat", "mesh.usdc"], 0);
    assert!(roundtrip.contains("point3f[] points"), "{roundtrip}");
    assert!(
        files
            .expect(&["cat", "--format", "usdc", "mesh.usda"], 2)
            .is_empty(),
        "no binary stdout"
    );
    files.expect(&["cat", "-o", "mesh.mtlx", "mesh.usda"], 2);
    assert!(
        !files.0.join("mesh.mtlx").exists(),
        "no empty export artifact"
    );

    let stats = files.expect(&["stats", "--json", "mesh.usdc"], 0);
    assert!(
        stats.contains(r#""retainedArrays":1,"materializedArrays":0"#),
        "{stats}"
    );
    assert!(stats.contains(r#""primsByType":{"Mesh":1}"#), "{stats}");
}

#[test]
fn tree_and_stats_use_the_same_explicit_payload_policy() {
    let files = Fixture::new();
    files.write(
        "stage.usda",
        r#"#usda 1.0
def Xform "World" (
    prepend payload = @./payload.usda@</Model>
) {
    custom int count = 3
    rel self = </World>
}
"#,
    );
    files.write(
        "payload.usda",
        "#usda 1.0\ndef Xform \"Model\" {\n def Mesh \"Geometry\" {}\n}\n",
    );
    let full = files.expect(&["tree", "stage.usda"], 0);
    assert!(full.contains("Geometry [Mesh]"), "{full}");
    let shallow = files.expect(&["tree", "--depth", "0", "stage.usda", "/World"], 0);
    assert_eq!(
        shallow.trim(),
        "/World [Xform]",
        "depth zero includes only the selected prim"
    );
    let unloaded = files.expect(
        &[
            "tree",
            "--unloaded",
            "--properties",
            "--json",
            "stage.usda",
            "/World",
        ],
        0,
    );
    assert!(
        unloaded.contains(r#""loaded":false,"hasPayload":true"#),
        "{unloaded}"
    );
    assert!(
        !unloaded.contains("Geometry") && unloaded.contains(r#""children":[]"#),
        "{unloaded}"
    );
    assert!(
        unloaded.contains(r#""name":"self","kind":"relationship""#),
        "{unloaded}"
    );
    let missing = files.expect(&["tree", "--json", "stage.usda", "/Missing"], 2);
    assert!(missing.contains(r#""code":"missing_prim""#), "{missing}");

    let loaded_stats = files.expect(&["stats", "--json", "stage.usda"], 0);
    assert!(
        loaded_stats.contains(r#""payloads":"loaded","layers":2,"prims":2"#),
        "{loaded_stats}"
    );
    let unloaded_stats = files.expect(&["stats", "--unloaded", "--json", "stage.usda"], 0);
    assert!(
        unloaded_stats.contains(r#""payloads":"unloaded","layers":1,"prims":1"#),
        "{unloaded_stats}"
    );
}

#[test]
fn zip_plans_writes_and_lists_localized_dependencies() {
    let files = Fixture::new();
    files.write(
        "stage.usda",
        r#"#usda 1.0
def Xform "World" (
    prepend references = @./model.usda@</Model>
) {
    asset texture = @./albedo.png@
}
"#,
    );
    files.write(
        "model.usda",
        "#usda 1.0\ndef Xform \"Model\" {\n def Scope \"Child\" {}\n}\n",
    );
    fs::write(files.0.join("albedo.png"), b"opaque texture bytes").unwrap();

    let plan = files.expect(&["zip", "--dry-run", "--json", "stage.usda"], 0);
    for expected in [
        r#""status":"planned""#,
        r#""member":"scene.usda""#,
        r#""authored":"./model.usda","rewritten":"layers/000000.usda""#,
        r#""authored":"./albedo.png","rewritten":"assets/000000.png""#,
    ] {
        assert!(plan.contains(expected), "missing {expected} in {plan}");
    }
    files.expect(&["zip", "-o", "packed.usdz", "stage.usda"], 0);
    let listing = files.expect(&["zip", "--list", "--json", "packed.usdz"], 0);
    assert!(
        listing.contains(r#""verification":"directoryOnly""#),
        "{listing}"
    );
    assert!(
        listing.contains(r#""path":"assets/000000.png""#),
        "{listing}"
    );
    let packed = files.expect(&["tree", "packed.usdz"], 0);
    assert!(packed.contains("Child [Scope]"), "{packed}");

    fs::remove_file(files.0.join("albedo.png")).unwrap();
    let missing = files.expect(&["zip", "--json", "-o", "incomplete.usdz", "stage.usda"], 1);
    assert!(
        missing.contains(r#""kind":"unresolved""#) && missing.contains("albedo.png"),
        "{missing}"
    );
    assert!(
        !files.0.join("incomplete.usdz").exists(),
        "incomplete plans do not write"
    );
}

#[test]
fn stitch_unions_samples_in_strongest_first_order() {
    let files = Fixture::new();
    files.write(
        "strong.usda",
        "#usda 1.0\ndef Xform \"Model\" {\n double height.timeSamples = { 1: 10, 2: 20 }\n}\n",
    );
    files.write(
        "weak.usda",
        "#usda 1.0\ndef Xform \"Model\" {\n double height.timeSamples = { 1: 100, 3: 30 }\n}\n",
    );
    files.expect(&["stitch", "-o", "out.usda", "strong.usda", "weak.usda"], 0);
    let text = files.expect(&["cat", "out.usda"], 0);
    for expected in ["1: 10", "2: 20", "3: 30"] {
        assert!(text.contains(expected), "missing {expected} in {text}");
    }
}

#[test]
fn stitch_clips_publishes_a_reopenable_bundle() {
    let files = Fixture::new();
    files.write("first.usda", "#usda 1.0\n(startTimeCode = 0\nendTimeCode = 1)\ndef Xform \"Model\" {\n double height.timeSamples = { 0: 10, 1: 20 }\n}\n");
    files.write("second.usda", "#usda 1.0\n(startTimeCode = 2\nendTimeCode = 3)\ndef Xform \"Model\" {\n double height.timeSamples = { 2: 30, 3: 40 }\n}\n");
    let args = [
        "stitch-clips",
        "--clip-path",
        "/Model",
        "-o",
        "bundle",
        "first.usda",
        "second.usda",
    ];
    files.expect(&args, 0);
    for layer in ["scene.usda", "topology.usda", "manifest.usda"] {
        assert!(
            files.0.join("bundle").join(layer).is_file(),
            "missing {layer}"
        );
    }
    let root = fs::read_to_string(files.0.join("bundle/scene.usda")).unwrap();
    assert!(root.contains("@../second.usda@"), "{root}");
    let sampled = files.expect(
        &[
            "explain",
            "--time",
            "2",
            "bundle/scene.usda",
            "/Model.height",
        ],
        0,
    );
    assert!(
        sampled.contains("30") && sampled.contains("second.usda"),
        "{sampled}"
    );
    files.expect(&args, 2);
}

#[test]
fn named_checks_and_targeted_dependencies_report_scope() {
    let files = Fixture::new();
    files.write(
        "stage.usda",
        r#"#usda 1.0
(defaultPrim = "Absent")
def Scope "World" {
    asset first = @./first.png@
    asset second = @./second.png@
}
"#,
    );
    let list = files.expect(&["check", "--list-rules", "--json"], 0);
    assert!(
        list.contains(r#""name":"DefaultPrim","timeDomain":"structural""#),
        "{list}"
    );
    let check = files.expect(
        &["check", "--rule", "DefaultPrim", "--json", "stage.usda"],
        1,
    );
    assert!(
        check.contains(r#""rules":"DefaultPrim""#) && check.contains(r#""rule":"DefaultPrim""#),
        "{check}"
    );
    assert!(!check.contains(".png"), "{check}");
    let unknown = files.expect(&["check", "--rule", "unknown", "--json", "stage.usda"], 2);
    assert!(unknown.contains(r#""code":"unknown_rule""#), "{unknown}");

    let dependency = files.expect(
        &[
            "deps",
            "--asset",
            "./first.png",
            "--spec",
            "/World.first",
            "--json",
            "stage.usda",
        ],
        0,
    );
    assert!(
        dependency.contains(r#""anchored":"#) && dependency.contains("first.png"),
        "{dependency}"
    );
    assert!(!dependency.contains("second.png"), "{dependency}");
    let not_found = files.expect(&["deps", "--asset", "other.png", "--json", "stage.usda"], 2);
    assert!(not_found.contains(r#""code":"missing_use""#), "{not_found}");
}
