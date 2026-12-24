// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

use alloc::sync::Arc;
use alloc::vec::Vec;

use layerstack::{
    EditTarget, InMemoryStore, LayerId, LiveStage, NoAssets, PropertySpec, PropertyType,
    StageOptions, Time, Transaction, Value,
};
use layerstack_schemas::usd_geom::{MeshEdit, PointInstancerEdit, SphereEdit};
use layerstack_schemas::usd_shade::MaterialBindingApi;
use layerstack_schemas::{MaterialPurpose, PrimEdit, PrimView, Scene, SchemaEdit};

use super::{DrawDiff, DrawList, DrawOptions, ItemId, ItemSource};

const SCENE: &str = r#"#usda 1.0
def Xform "World" {
    def Xform "Rocks" {
        def Mesh "Rock" {
            int[] faceVertexCounts = [4]
            int[] faceVertexIndices = [0, 1, 2, 3]
            point3f[] points.timeSamples = {
                1: [(0, 0, 0), (1, 0, 0), (1, 1, 0), (0, 1, 0)],
                2: [(0, 0, 1), (1, 0, 1), (1, 1, 1), (0, 1, 1)],
            }
        }
        def Sphere "Pebble" {
            double radius = 0.5
        }
        def Sphere "Stone" {
            double radius = 0.5
        }
    }
    def Xform "Beacons" {
        def Xform "North" (
            instanceable = true
            prepend references = </Beacon>
        ) {
            double3 xformOp:translate = (1, 0, 0)
            uniform token[] xformOpOrder = ["xformOp:translate"]
        }
        def Xform "South" (
            instanceable = true
            prepend references = </Beacon>
        ) {
            double3 xformOp:translate = (-1, 0, 0)
            uniform token[] xformOpOrder = ["xformOp:translate"]
        }
    }
    def PointInstancer "Stones" {
        rel prototypes = </World/Stones/Prototypes/Stone>
        int[] protoIndices = [0, 0, 0]
        point3f[] positions = [(0, 0, 0), (1, 0, 0), (2, 0, 0)]
        def Scope "Prototypes" {
            def Cube "Stone" {
                double size = 0.25
            }
        }
    }
}
def Scope "Looks" {
    def Material "Red" {
    }
}
class Xform "Beacon" {
    def Cube "Post" {
        double size = 0.5
    }
    def Sphere "Bulb" {
        double radius = 0.25
    }
}
"#;

struct Fixture {
    store: InMemoryStore,
    live: LiveStage,
    list: DrawList,
}

impl Fixture {
    fn new() -> (Self, DrawDiff) {
        let mut store = InMemoryStore::default();
        let read = layerstack_io::usda::read_usda(
            SCENE,
            LayerId(1),
            store.tokens(),
            store.paths(),
            &mut NoAssets,
        );
        assert!(
            !read.has_errors(),
            "{:?}",
            read.diagnostics().collect::<Vec<_>>()
        );
        store.insert_layer(read.emitted.layer);
        let schemas = Arc::new(layerstack_schemas::openusd(store.tokens()));
        let live = LiveStage::compose(
            &mut store,
            LayerId(1),
            StageOptions {
                schemas: Some(schemas),
                ..StageOptions::default()
            },
        );
        let mut list = DrawList::new(DrawOptions {
            time: Time::at(1.0),
            ..DrawOptions::default()
        });
        let diff = list.refresh(&Scene::new(live.stage(), &store));
        (Self { store, live, list }, diff)
    }

    /// Applies the edit `author` makes and hands the changes to the list.
    fn edit(&mut self, author: impl FnOnce(&mut SchemaEdit<'_>)) -> DrawDiff {
        let mut edit = SchemaEdit::new(
            self.live.stage(),
            &mut self.store,
            EditTarget::for_layer(LayerId(1)),
        )
        .unwrap();
        author(&mut edit);
        let transaction = edit.finish();
        self.apply(&transaction)
    }

    fn apply(&mut self, transaction: &Transaction) -> DrawDiff {
        let applied = self.live.apply(&mut self.store, transaction).unwrap();
        let scene = Scene::new(self.live.stage(), &self.store);
        self.list.apply_changes(&scene, &applied.changes)
    }

    fn path(&self, text: &str) -> layerstack::PathId {
        self.store.path(text)
    }

    /// The item drawing `path` (a gprim, or a prototype's gprim in its
    /// first instance, or an instancer's prototype).
    fn item(&self, text: &str) -> ItemId {
        let path = self.path(text);
        self.list
            .items()
            .find(|item| item.prim == path)
            .unwrap_or_else(|| panic!("no item draws {text}"))
            .id
    }
}

#[test]
fn a_refresh_groups_instances_and_shares_equal_shapes() {
    let (fixture, diff) = Fixture::new();
    let list = &fixture.list;
    // The rock, two pebble-sized spheres, the beacon's post and bulb
    // (one item each for both instances) and the instancer's stone.
    assert_eq!(list.len(), 6);
    assert_eq!(diff.added.len(), 6);
    // One plan for the rock; four tessellations: the two spheres of
    // radius 0.5 share one.
    assert_eq!(diff.work.triangulations, 1);
    assert_eq!(diff.work.tessellations, 4);
    assert_eq!(diff.buffers_added.len(), 5);
    let pebble = list.item(fixture.item("/World/Rocks/Pebble")).unwrap();
    let stone = list.item(fixture.item("/World/Rocks/Stone")).unwrap();
    assert_eq!(pebble.buffer, stone.buffer);
    // A mesh's buffer says which point each vertex came from; a
    // tessellated shape's names none.
    let rock = list.item(fixture.item("/World/Rocks/Rock")).unwrap();
    let rock = list.buffers(rock.buffer).unwrap();
    assert_eq!(rock.vertex_points(), Some(&[0, 1, 2, 3][..]));
    assert_eq!(list.buffers(pebble.buffer).unwrap().vertex_points(), None);
    let post = list
        .item(fixture.item("/World/Beacons/North/Post"))
        .unwrap();
    assert!(matches!(post.source, ItemSource::Prototype { .. }));
    assert_eq!(
        post.instances,
        [
            fixture.path("/World/Beacons/North/Post"),
            fixture.path("/World/Beacons/South/Post")
        ]
    );
    // Row-vector matrices: the translation is the last row.
    assert_eq!(post.matrices[0][3], [1.0, 0.0, 0.0, 1.0]);
    assert_eq!(post.matrices[1][3], [-1.0, 0.0, 0.0, 1.0]);
    let stones = list
        .item(fixture.item("/World/Stones/Prototypes/Stone"))
        .unwrap();
    assert_eq!(stones.ids, [0, 1, 2]);
    assert_eq!(stones.matrices[2][3], [2.0, 0.0, 0.0, 1.0]);
    // Nothing changed: a second refresh reads everything and rebuilds
    // nothing.
    let (mut fixture, _) = Fixture::new();
    let scene = Scene::new(fixture.live.stage(), &fixture.store);
    let again = fixture.list.refresh(&scene);
    assert!(again.is_empty(), "{again:?}");
    assert_eq!(again.work.triangulations + again.work.tessellations, 0);
    assert_eq!(again.work.buffers_reused, 6);
}

#[test]
fn a_property_edit_on_one_prim_touches_only_its_item() {
    let (mut fixture, _) = Fixture::new();
    let pebble = fixture.item("/World/Rocks/Pebble");
    let path = fixture.path("/World/Rocks/Pebble");
    let diff = fixture.edit(|edit| {
        SphereEdit::new(edit, path)
            .unwrap()
            .unwrap()
            .set_radius(edit, 0.75);
    });
    // The pebble draws a new tessellation; the stone keeps the old one.
    assert_eq!(diff.rebound, [pebble]);
    assert_eq!(diff.work.dependency_visits, 1);
    assert_eq!(diff.buffers_added.len(), 1);
    assert!(diff.freed.is_empty() && diff.matrices.is_empty() && diff.added.is_empty());
    assert_eq!(diff.work.items_read, 1);
    assert_eq!(diff.work.items_untouched, 5);
    assert_eq!(diff.work.tessellations, 1);
    assert_eq!(diff.work.triangulations, 0);
    assert_eq!(diff.work.prims_traversed, 0);
}

#[test]
fn a_time_change_refills_an_animated_mesh_without_triangulating() {
    let (mut fixture, _) = Fixture::new();
    let rock = fixture.item("/World/Rocks/Rock");
    let buffer = fixture.list.item(rock).unwrap().buffer;
    let scene = Scene::new(fixture.live.stage(), &fixture.store);
    let diff = fixture.list.set_time(&scene, Time::at(2.0));
    assert_eq!(diff.refilled, [buffer]);
    assert!(diff.rebuilt.is_empty() && diff.matrices.is_empty() && diff.rebound.is_empty());
    assert_eq!(diff.work.refills, 1);
    assert_eq!(diff.work.triangulations, 0);
    assert_eq!(diff.work.tessellations, 0);
    // Nothing the other items read is animated: none was read.
    assert_eq!(diff.work.items_read, 1);
    assert_eq!(diff.work.items_untouched, 5);
    assert_eq!(diff.work.items_time_invariant, 5);
    assert_eq!(diff.work.buffers_reused, 0);
    let buffers = fixture.list.buffers(buffer).unwrap();
    assert_eq!(buffers.revision, 1);
    assert!(buffers.buffers.positions.iter().all(|p| p[2] == 1.0));
}

/// An edit that animates a static input makes its items read at the
/// next time, and undoing it makes them time-invariant again: a sample
/// on the pebble's radius reaches the pebble alone, one on the rocks'
/// transform every item beneath them, one on a beacon instance's
/// visibility the beacon's items.
#[test]
fn edits_that_animate_an_input_make_its_items_read_at_a_new_time() {
    let (mut fixture, _) = Fixture::new();
    let rock = fixture.item("/World/Rocks/Rock");
    let pebble = fixture.item("/World/Rocks/Pebble");
    let stone = fixture.item("/World/Rocks/Stone");
    let read_at = |fixture: &mut Fixture, time: f64| {
        let scene = Scene::new(fixture.live.stage(), &fixture.store);
        let diff = fixture.list.set_time(&scene, Time::at(time));
        assert_eq!(
            diff.work.items_read + diff.work.items_time_invariant,
            6,
            "every item read or skipped"
        );
        diff
    };
    let property = |fixture: &Fixture, path: &str, name: &str| {
        let name = fixture.store.tokens().intern(name);
        EditTarget::for_layer(LayerId(1))
            .property(layerstack::PropertyPath::new(fixture.path(path), name))
    };
    let token = |fixture: &Fixture, text: &str| Value::Token(fixture.store.tokens().intern(text));

    let mut sample = Transaction::new();
    sample.set_time_sample(
        property(&fixture, "/World/Rocks/Pebble", "radius"),
        3.0,
        Value::Double(2.0),
    );
    let applied = fixture.live.apply(&mut fixture.store, &sample).unwrap();
    let scene = Scene::new(fixture.live.stage(), &fixture.store);
    let diff = fixture.list.apply_changes(&scene, &applied.changes);
    // A single sample holds at every numeric time: the pebble is
    // larger already.
    assert_eq!(diff.work.items_read, 1);
    assert_eq!(diff.rebound, [pebble]);
    let diff = read_at(&mut fixture, 3.0);
    assert_eq!(diff.work.items_read, 2, "the rock and the pebble");
    let undo = fixture.apply(&applied.inverse);
    assert_eq!(undo.rebound, [pebble], "back to the radius at default");
    assert_eq!(
        read_at(&mut fixture, 4.0).work.items_read,
        1,
        "the rock alone"
    );

    let typed = |name: &str| PropertySpec::typed_attribute(PropertyType::parse(name).unwrap());
    let mut moving = Transaction::new();
    moving.create_property(
        property(&fixture, "/World/Rocks", "xformOpOrder"),
        typed("token[]").with_default(Value::array(alloc::vec![token(
            &fixture,
            "xformOp:translate"
        )])),
    );
    let translate = property(&fixture, "/World/Rocks", "xformOp:translate");
    moving.create_property(translate.clone(), typed("double3"));
    moving.set_time_sample(translate.clone(), 5.0, Value::Vec3d([0.0, 5.0, 0.0]));
    moving.set_time_sample(translate, 7.0, Value::Vec3d([0.0, 7.0, 0.0]));
    let diff = fixture.apply(&moving);
    assert_eq!(diff.work.items_read, 3, "the items beneath the rocks");
    let diff = read_at(&mut fixture, 7.0);
    assert_eq!(diff.work.items_read, 3);
    assert_eq!(diff.matrices, [rock, pebble, stone]);

    let mut blink = Transaction::new();
    let visibility = property(&fixture, "/World/Beacons/North", "visibility");
    blink.create_property(visibility.clone(), typed("token"));
    blink.set_time_sample(visibility, 6.0, token(&fixture, "invisible"));
    fixture.apply(&blink);
    let diff = read_at(&mut fixture, 8.0);
    // The rocks (moving) and the beacon's post and bulb (blinking).
    assert_eq!(diff.work.items_read, 5);
    assert_eq!(diff.work.items_time_invariant, 1, "the stones");
}

/// A prim of a schema derived from `Mesh`, or from a shape, is drawn
/// as one (`IsA`), as the TypeScript draw list draws it.
#[test]
fn prims_of_derived_schemas_are_drawn_as_their_base() {
    use layerstack::{SchemaDefinition, SchemaRegistry};
    let mut store = InMemoryStore::default();
    let read = layerstack_io::usda::read_usda(
        r#"#usda 1.0
def Xform "Lab" {
    def RockMesh "Rock" {
        int[] faceVertexCounts = [4]
        int[] faceVertexIndices = [0, 1, 2, 3]
        point3f[] points = [(0, 0, 0), (1, 0, 0), (1, 1, 0), (0, 1, 0)]
    }
    def Lamp "Lamp" {
        double radius = 0.25
    }
    def Robot "Robot" {
    }
}
"#,
        LayerId(1),
        store.tokens(),
        store.paths(),
        &mut NoAssets,
    );
    store.insert_layer(read.emitted.layer);
    let tokens = store.tokens();
    let mut builder = SchemaRegistry::builder();
    layerstack_schemas::register(&mut builder, layerstack_schemas::Domain::ALL, tokens).unwrap();
    for (name, base) in [("RockMesh", "Mesh"), ("Lamp", "Sphere"), ("Robot", "Xform")] {
        builder.register(
            SchemaDefinition::typed(tokens.intern(name)).with_parent(tokens.intern(base)),
        );
    }
    let schemas = Arc::new(builder.build(tokens));
    let live = LiveStage::compose(
        &mut store,
        LayerId(1),
        StageOptions {
            schemas: Some(schemas),
            ..StageOptions::default()
        },
    );
    let mut list = DrawList::new(DrawOptions::default());
    let diff = list.refresh(&Scene::new(live.stage(), &store));
    let drawn: Vec<_> = list
        .items()
        .map(|item| store.paths().display(item.prim, store.tokens()))
        .collect();
    assert_eq!(drawn, ["/Lab/Rock", "/Lab/Lamp"]);
    assert_eq!(diff.work.triangulations, 1);
    assert_eq!(diff.work.tessellations, 1);
    let lamp = list
        .items()
        .find(|item| item.prim == store.path("/Lab/Lamp"))
        .unwrap();
    assert_eq!(
        list.buffers(lamp.buffer).unwrap().shape,
        Some(crate::shapes::Shape::Sphere { radius: 0.25 })
    );
}

/// A prim's own metadata changes the prim info-only, apart from its
/// properties, and nothing the list holds reads it: nothing is read,
/// though the prim, and the rock beneath it, are drawn.
#[test]
fn prim_metadata_reads_nothing() {
    let (mut fixture, _) = Fixture::new();
    for path in ["/World/Rocks", "/World/Rocks/Rock"] {
        let prim = fixture.path(path);
        let mut edit = Transaction::new();
        edit.set_metadata(
            EditTarget::for_layer(LayerId(1)).prim(prim),
            fixture.store.tokens().intern("documentation"),
            layerstack::FieldValue::Value(Value::string("granite")),
        );
        let applied = fixture.live.apply(&mut fixture.store, &edit).unwrap();
        assert_eq!(applied.changes.changed_info_only, [prim], "{path}");
        assert!(applied.changes.changed_properties.is_empty(), "{path}");
        let scene = Scene::new(fixture.live.stage(), &fixture.store);
        let diff = fixture.list.apply_changes(&scene, &applied.changes);
        assert!(diff.is_empty(), "{path}: {diff:?}");
        assert_eq!(diff.work.items_read, 0, "{path}");
        assert_eq!(diff.work.prims_traversed, 0, "{path}");
    }
}

/// Stage metadata (the root layer's `documentation`, `metersPerUnit`,
/// `upAxis`, `startTimeCode`) changes the pseudo-root info-only, and
/// nothing the list holds reads it: nothing is read.
#[test]
fn stage_metadata_reads_nothing() {
    let (mut fixture, _) = Fixture::new();
    let root = fixture.path("/");
    let tokens = fixture.store.tokens();
    let fields = [
        ("documentation", Value::string("rocks and beacons")),
        ("metersPerUnit", Value::Double(0.01)),
        ("upAxis", Value::Token(tokens.intern("Z"))),
        ("startTimeCode", Value::Double(1.0)),
    ];
    for (key, value) in fields {
        let mut edit = Transaction::new();
        edit.set_layer_metadata(
            LayerId(1),
            fixture.store.tokens().intern(key),
            layerstack::FieldValue::Value(value),
        );
        let applied = fixture.live.apply(&mut fixture.store, &edit).unwrap();
        assert_eq!(applied.changes.changed_info_only, [root], "{key}");
        let scene = Scene::new(fixture.live.stage(), &fixture.store);
        let diff = fixture.list.apply_changes(&scene, &applied.changes);
        assert!(diff.is_empty(), "{key}: {diff:?}");
        assert_eq!(diff.work.items_read, 0, "{key}");
        assert_eq!(diff.work.items_untouched, 6, "{key}");
        assert_eq!(diff.work.prims_traversed, 0, "{key}");
        assert_eq!(
            diff.work.lights_read + diff.work.cameras_read + diff.work.materials_read,
            0,
            "{key}"
        );
    }
}

/// A quad authoring `st` and `st1`, whose material reads `st1`
/// (`UsdPrimvarReader_float2` `varname`), split where either differs.
const UV_SETS: &str = r#"#usda 1.0
def Mesh "Plate" (
    prepend apiSchemas = ["MaterialBindingAPI"]
) {
    int[] faceVertexCounts = [3, 3]
    int[] faceVertexIndices = [0, 1, 2, 0, 2, 3]
    point3f[] points = [(0, 0, 0), (1, 0, 0), (1, 1, 0), (0, 1, 0)]
    texCoord2f[] primvars:st = [(0, 0), (1, 0), (1, 1), (0, 1)] (
        interpolation = "vertex"
    )
    texCoord2f[] primvars:st1 = [(0, 0), (2, 0), (2, 2), (0, 2), (5, 5), (5, 5)] (
        interpolation = "faceVarying"
    )
    rel material:binding = </Looks/Tiled>
}
def Scope "Looks" {
    def Material "Tiled" {
        token outputs:surface.connect = </Looks/Tiled/Surface.outputs:surface>
        token inputs:coordinates = "st1"
        def Shader "Surface" {
            uniform token info:id = "UsdPreviewSurface"
            color3f inputs:diffuseColor.connect = </Looks/Tiled/Texture.outputs:rgb>
            token outputs:surface
        }
        def Shader "Texture" {
            uniform token info:id = "UsdUVTexture"
            asset inputs:file = @tile.png@
            float2 inputs:st.connect = </Looks/Tiled/Reader.outputs:result>
            float3 outputs:rgb
        }
        def Shader "Reader" {
            uniform token info:id = "UsdPrimvarReader_float2"
            string inputs:varname.connect = </Looks/Tiled.inputs:coordinates>
            float2 outputs:result
        }
    }
}
"#;

/// Compares the live buffer against a fresh draw list after editing a UV
/// channel the material was already reading.
fn edit_welded_uv_set(
    initial: Option<&str>,
    interpolation: &str,
    edited: &[[f32; 2]],
    refills: u32,
) {
    let uv_line = r#"    texCoord2f[] primvars:st1 = [(0, 0), (2, 0), (2, 2), (0, 2), (5, 5), (5, 5)] (
        interpolation = "faceVarying"
    )
"#;
    let text = UV_SETS
        .replace(uv_line, initial.unwrap_or_default())
        .replace(
            "    rel material:binding = </Looks/Tiled>",
            "    int[] primvars:st:indices = [0, 1, 2, 3]\n    rel material:binding = </Looks/Tiled>",
        );
    let (mut store, mut live) = compose(&text);
    let mut warm = DrawList::new(DrawOptions::default());
    warm.refresh(&Scene::new(live.stage(), &store));
    let key = warm.items().next().unwrap().buffer;
    let initial_buffer = &warm.buffers(key).unwrap().buffers;
    assert_eq!(initial_buffer.positions.len(), 4);
    assert_eq!(initial_buffer.uv_sets.len(), usize::from(initial.is_some()));

    let path = store.path("/Plate");
    let value = layerstack_schemas::value::write_float2_array(edited, store.tokens());
    let mut edit =
        SchemaEdit::new(live.stage(), &mut store, EditTarget::for_layer(LayerId(1))).unwrap();
    let mesh = MeshEdit::new(&edit, path).unwrap().unwrap();
    mesh.create_nonindexed_primvar(
        &mut edit,
        "st1",
        PropertyType::parse("texCoord2f[]").unwrap(),
        value,
        interpolation,
        1,
    )
    .unwrap();
    let transaction = edit.finish();
    let applied = live.apply(&mut store, &transaction).unwrap();
    let scene = Scene::new(live.stage(), &store);
    let diff = warm.apply_changes(&scene, &applied.changes);
    let mut fresh = DrawList::new(DrawOptions::default());
    fresh.refresh(&scene);
    let warm_buffers = &warm.buffers(key).unwrap().buffers;
    let fresh_buffers = &fresh
        .buffers(fresh.items().next().unwrap().buffer)
        .unwrap()
        .buffers;
    let per_corner = |buffer: &crate::MeshBuffers| {
        buffer
            .indices
            .iter()
            .enumerate()
            .map(|(i, &index)| {
                let vertex = index as usize;
                (
                    buffer.triangle_faces[i / 3],
                    buffer.positions[vertex],
                    buffer.st.as_ref().unwrap()[vertex],
                    buffer.uv_sets.first().map(|uv| uv.values[vertex]),
                )
            })
            .collect::<Vec<_>>()
    };
    let warm_corners = per_corner(warm_buffers);
    let fresh_corners = per_corner(fresh_buffers);
    assert_eq!(warm.items().next().unwrap().buffer, key);
    assert_eq!(warm_corners, fresh_corners);
    assert_eq!(warm_buffers.positions.len(), fresh_buffers.positions.len());
    assert!(warm_corners.iter().all(|(_, p, st, _)| *st == [p[0], p[1]]));
    let expected = if interpolation == "faceVarying" {
        [1., 1.]
    } else {
        [2., 1.]
    };
    assert!(warm_corners.contains(&(0, [1., 1., 0.], [1., 1.], Some(expected))));
    assert!(warm_corners.contains(&(1, [1., 1., 0.], [1., 1.], Some([2., 1.]))));
    assert_eq!(diff.work.refills, refills);
    assert_eq!(diff.work.triangulations, 0);
    assert_eq!(diff.work.repacks, 1 - refills);
}

const WELDED_UV_SET: &str = r#"    texCoord2f[] primvars:st1 = [(0, 0), (1, 0), (1, 1), (0, 0), (1, 1), (0, 1)] (
        interpolation = "faceVarying"
    )
"#;
const SPLIT_UVS: [[f32; 2]; 6] = [[0., 0.], [1., 0.], [1., 1.], [0., 0.], [2., 1.], [0., 1.]];

#[test]
fn live_uv_edit_splits_previously_shared_vertices() {
    edit_welded_uv_set(Some(WELDED_UV_SET), "faceVarying", &SPLIT_UVS, 0);
}

#[test]
fn live_uv_edit_adds_a_channel_the_material_already_reads() {
    edit_welded_uv_set(None, "faceVarying", &SPLIT_UVS, 0);
}

#[test]
fn live_uv_edit_refills_compatible_vertex_values() {
    let initial = r#"    texCoord2f[] primvars:st1 = [(0, 0), (1, 0), (1, 1), (0, 1)] (
        interpolation = "vertex"
    )
"#;
    edit_welded_uv_set(
        Some(initial),
        "vertex",
        &[[0., 0.], [1., 0.], [2., 1.], [0., 1.]],
        1,
    );
}

/// A material reading `st1` gets the mesh a buffer channel of its own,
/// planned once; making it read `st` instead plans the mesh again
/// without it, listed as rebuilt.
#[test]
fn a_material_reading_another_uv_set_gets_its_channel() {
    let mut store = InMemoryStore::default();
    let read = layerstack_io::usda::read_usda(
        UV_SETS,
        LayerId(1),
        store.tokens(),
        store.paths(),
        &mut NoAssets,
    );
    assert!(
        !read.has_errors(),
        "{:?}",
        read.diagnostics().collect::<Vec<_>>()
    );
    store.insert_layer(read.emitted.layer);
    let schemas = Arc::new(layerstack_schemas::openusd(store.tokens()));
    let mut live = LiveStage::compose(
        &mut store,
        LayerId(1),
        StageOptions {
            schemas: Some(schemas),
            ..StageOptions::default()
        },
    );
    let mut list = DrawList::new(DrawOptions::default());
    let diff = list.refresh(&Scene::new(live.stage(), &store));
    assert_eq!(diff.work.triangulations, 1, "planned once, with st1");
    assert_eq!(diff.work.materials_read, 1, "read once");
    let item = list.items().next().unwrap();
    let buffers = &list.buffers(item.buffer).unwrap().buffers;
    assert_eq!(buffers.uv_sets.len(), 1);
    assert_eq!(buffers.uv_sets[0].name, "st1");
    // The second face's st1 differs at the shared corners: six
    // vertices, not four.
    assert_eq!(buffers.positions.len(), 6);
    let at = |position: [f32; 3], face: u32| {
        (0..buffers.positions.len())
            .find(|&v| {
                buffers.positions[v] == position
                    && buffers.indices[3 * face as usize..3 * face as usize + 3]
                        .contains(&u32::try_from(v).unwrap())
            })
            .unwrap()
    };
    assert_eq!(buffers.uv_sets[0].values[at([1., 1., 0.], 0)], [2., 2.]);
    assert_eq!(buffers.uv_sets[0].values[at([1., 1., 0.], 1)], [5., 5.]);
    assert_eq!(
        buffers.st.as_ref().unwrap()[at([1., 1., 0.], 1)],
        [1., 1.],
        "st drawn as well"
    );
    let report = list.buffers(item.buffer).unwrap().report().unwrap();
    assert_eq!(report.uv_sets.len(), 1);

    let key = item.buffer;
    let coordinates = store.tokens().intern("inputs:coordinates");
    let mut back = Transaction::new();
    back.set_default(
        EditTarget::for_layer(LayerId(1)).property(layerstack::PropertyPath::new(
            store.path("/Looks/Tiled"),
            coordinates,
        )),
        Value::Token(store.tokens().intern("st")),
    );
    let applied = live.apply(&mut store, &back).unwrap();
    let diff = list.apply_changes(&Scene::new(live.stage(), &store), &applied.changes);
    assert_eq!(diff.materials_changed, [store.path("/Looks/Tiled")]);
    assert!(list.uv_users.is_empty(), "last st1 reader unbound");
    assert_eq!(diff.rebuilt, [key]);
    assert_eq!(diff.work.triangulations, 0);
    assert_eq!(diff.work.repacks, 1);
    let buffers = &list.buffers(key).unwrap().buffers;
    assert!(buffers.uv_sets.is_empty());
    assert_eq!(buffers.positions.len(), 4);
}

/// `text` composed with the OpenUSD schemas.
fn compose(text: &str) -> (InMemoryStore, LiveStage) {
    let mut store = InMemoryStore::default();
    let read = layerstack_io::usda::read_usda(
        text,
        LayerId(1),
        store.tokens(),
        store.paths(),
        &mut NoAssets,
    );
    assert!(
        !read.has_errors(),
        "{:?}",
        read.diagnostics().collect::<Vec<_>>()
    );
    store.insert_layer(read.emitted.layer);
    let schemas = Arc::new(layerstack_schemas::openusd(store.tokens()));
    let live = LiveStage::compose(
        &mut store,
        LayerId(1),
        StageOptions {
            schemas: Some(schemas),
            ..StageOptions::default()
        },
    );
    (store, live)
}

/// A material reading the primvar `varname` through a texture.
fn reading(name: &str, varname: &str) -> alloc::string::String {
    alloc::format!(
        r#"
    def Material "{name}" {{
        token outputs:surface.connect = </Looks/{name}/Surface.outputs:surface>
        {varname}
        def Shader "Surface" {{
            uniform token info:id = "UsdPreviewSurface"
            color3f inputs:diffuseColor.connect = </Looks/{name}/Texture.outputs:rgb>
            token outputs:surface
        }}
        def Shader "Texture" {{
            uniform token info:id = "UsdUVTexture"
            asset inputs:file = @tile.png@
            float2 inputs:st.connect = </Looks/{name}/Reader.outputs:result>
            float3 outputs:rgb
        }}
        def Shader "Reader" {{
            uniform token info:id = "UsdPrimvarReader_float2"
            string inputs:varname.connect = </Looks/{name}.inputs:coordinates>
            float2 outputs:result
        }}
    }}"#
    )
}

/// Two instances of one card, bound to materials reading different
/// sets: two prototype groups drawing one buffer, planned once with
/// both sets on the diff that adds them.
#[test]
fn a_prototypes_groups_plan_their_mesh_once_with_every_set() {
    let text = alloc::format!(
        r#"#usda 1.0
def Xform "World" {{
    def Xform "North" (
        instanceable = true
        prepend references = </Card>
        prepend apiSchemas = ["MaterialBindingAPI"]
    ) {{
        rel material:binding = </Looks/Near>
    }}
    def Xform "South" (
        instanceable = true
        prepend references = </Card>
        prepend apiSchemas = ["MaterialBindingAPI"]
    ) {{
        rel material:binding = </Looks/Far>
    }}
}}
class Xform "Card" {{
    def Mesh "Face" {{
        int[] faceVertexCounts = [4]
        int[] faceVertexIndices = [0, 1, 2, 3]
        point3f[] points = [(0, 0, 0), (1, 0, 0), (1, 1, 0), (0, 1, 0)]
        texCoord2f[] primvars:st1 = [(0, 0), (2, 0), (2, 2), (0, 2)] (
            interpolation = "vertex"
        )
        texCoord2f[] primvars:st2 = [(0, 0), (3, 0), (3, 3), (0, 3)] (
            interpolation = "vertex"
        )
    }}
}}
def Scope "Looks" {{{}{}
}}
"#,
        reading("Near", r#"token inputs:coordinates = "st1""#),
        reading("Far", r#"token inputs:coordinates = "st2""#),
    );
    let (store, live) = compose(&text);
    let mut list = DrawList::new(DrawOptions::default());
    let diff = list.refresh(&Scene::new(live.stage(), &store));
    assert_eq!(diff.added.len(), 2, "one group per material");
    assert_eq!(diff.work.triangulations, 1, "planned once");
    assert!(diff.rebuilt.is_empty());
    let mut items = list.items();
    let (first, second) = (items.next().unwrap(), items.next().unwrap());
    assert_eq!(first.buffer, second.buffer);
    let buffers = &list.buffers(first.buffer).unwrap().buffers;
    let names: Vec<&str> = buffers
        .uv_sets
        .iter()
        .map(|set| set.name.as_str())
        .collect();
    assert_eq!(names, ["st1", "st2"]);
}

/// A `varname` that varies over time: `set_time` reads the material
/// again and plans the mesh again with the set it names, and the set's
/// own time samples then refill it.
#[test]
fn set_time_follows_a_varname_that_varies() {
    let text = alloc::format!(
        r#"#usda 1.0
def Mesh "Plate" (
    prepend apiSchemas = ["MaterialBindingAPI"]
) {{
    int[] faceVertexCounts = [4]
    int[] faceVertexIndices = [0, 1, 2, 3]
    point3f[] points = [(0, 0, 0), (1, 0, 0), (1, 1, 0), (0, 1, 0)]
    texCoord2f[] primvars:st1 (
        interpolation = "vertex"
    )
    texCoord2f[] primvars:st1.timeSamples = {{
        0: [(0, 0), (2, 0), (2, 2), (0, 2)],
        20: [(0, 0), (4, 0), (4, 4), (0, 4)],
    }}
    rel material:binding = </Looks/Shifting>
}}
def Scope "Looks" {{{}
}}
"#,
        reading(
            "Shifting",
            r#"token inputs:coordinates.timeSamples = {0: "st", 10: "st1"}"#
        ),
    );
    let (store, live) = compose(&text);
    let scene = Scene::new(live.stage(), &store);
    let mut list = DrawList::new(DrawOptions {
        time: Time::at(0.0),
        ..DrawOptions::default()
    });
    list.refresh(&scene);
    let key = list.items().next().unwrap().buffer;
    assert!(list.buffers(key).unwrap().buffers.uv_sets.is_empty());

    let diff = list.set_time(&scene, Time::at(10.0));
    assert_eq!(diff.materials_changed, [store.path("/Looks/Shifting")]);
    assert_eq!(diff.rebuilt, [key]);
    assert_eq!(diff.work.triangulations, 0);
    assert_eq!(diff.work.repacks, 1);
    let buffers = &list.buffers(key).unwrap().buffers;
    assert_eq!(buffers.uv_sets[0].name, "st1");
    assert_eq!(
        buffers.uv_sets[0].values[2],
        [3., 3.],
        "st1 between samples"
    );

    // `st1` is drawn now, and its samples make the mesh read again.
    let diff = list.set_time(&scene, Time::at(20.0));
    assert_eq!(diff.refilled, [key]);
    assert_eq!(diff.work.triangulations, 0);
    let buffers = &list.buffers(key).unwrap().buffers;
    assert_eq!(buffers.uv_sets[0].values[2], [4., 4.]);

    // And back: planned again without it.
    let diff = list.set_time(&scene, Time::at(0.0));
    assert_eq!(diff.rebuilt, [key]);
    assert!(list.buffers(key).unwrap().buffers.uv_sets.is_empty());
}

/// Geometry that value clips may supply, while the clip set's manifest
/// is not loaded: whether it varies is unknown, so `set_time` reads it
/// again rather than skip it as time-invariant.
#[test]
fn set_time_rereads_geometry_whose_clips_are_not_loaded() {
    let text = r#"#usda 1.0
def Mesh "Plate" (
    clips = {
        dictionary default = {
            asset[] assetPaths = [@./motion.usda@]
            asset manifestAssetPath = @./manifest.usda@
            string primPath = "/Motion"
            double2[] active = [(0, 0)]
        }
    }
    prepend references = </Base>
) {
}
class Mesh "Base" {
    int[] faceVertexCounts = [4]
    int[] faceVertexIndices = [0, 1, 2, 3]
    point3f[] points = [(0, 0, 0), (1, 0, 0), (1, 1, 0), (0, 1, 0)]
}
"#;
    let (store, live) = compose(text);
    let scene = Scene::new(live.stage(), &store);
    let points = store.property_path("/Plate.points");
    let attribute = live.stage().view(&store).attribute(points).unwrap();
    assert!(attribute.value_source_might_be_time_varying());
    let mut list = DrawList::new(DrawOptions {
        time: Time::at(0.0),
        ..DrawOptions::default()
    });
    list.refresh(&scene);
    let diff = list.set_time(&scene, Time::at(10.0));
    assert_eq!(diff.work.items_time_invariant, 0, "the plate is read again");
}

/// An instancer whose instances only turn over time keeps the matrix
/// path: its items' matrices and its lights are read again, and nothing
/// is derived; one sampling `ids` is derived again. A time sample
/// authored on the turning one's `protoIndices` makes the next time
/// change derive it too.
#[test]
fn only_an_instancer_whose_instances_might_differ_is_derived_again() {
    let text = r#"#usda 1.0
def PointInstancer "Turning" {
    rel prototypes = [</Turning/Protos/Lamp>]
    int[] protoIndices = [0, 0]
    point3f[] positions = [(0, 0, 0), (2, 0, 0)]
    quath[] orientations.timeSamples = {
        0: [(1, 0, 0, 0), (1, 0, 0, 0)],
        10: [(0, 0, 1, 0), (0, 0, 1, 0)],
    }
    def Scope "Protos" {
        def Xform "Lamp" {
            def Cube "Base" {
                double size = 0.5
                double3 xformOp:translate = (1, 0, 0)
                uniform token[] xformOpOrder = ["xformOp:translate"]
            }
            def SphereLight "Bulb" {
                double3 xformOp:translate = (0, 1, 0)
                uniform token[] xformOpOrder = ["xformOp:translate"]
            }
        }
    }
}
def PointInstancer "Hopping" {
    rel prototypes = [</Hopping/Protos/Rock>]
    int[] protoIndices = [0, 0]
    int64[] ids.timeSamples = {
        0: [1, 2],
        10: [2, 3],
    }
    point3f[] positions = [(0, 0, 4), (1, 0, 4)]
    def Scope "Protos" {
        def Sphere "Rock" {
            double radius = 0.1
        }
    }
}
"#;
    let (mut store, mut live) = compose(text);
    let mut list = DrawList::new(DrawOptions {
        time: Time::at(0.0),
        ..DrawOptions::default()
    });
    let diff = list.refresh(&Scene::new(live.stage(), &store));
    assert_eq!(diff.work.instancers_rederived, 2, "both discovered");
    let item = |list: &DrawList, prim: &str| {
        let prim = store.path(prim);
        list.items().find(|item| item.prim == prim).unwrap().id
    };
    let base = item(&list, "/Turning/Protos/Lamp/Base");
    let rock = item(&list, "/Hopping/Protos/Rock");
    let lights = list.lights().count();

    let diff = list.set_time(&Scene::new(live.stage(), &store), Time::at(10.0));
    assert_eq!(diff.work.instancers_rederived, 1, "the hopping one alone");
    assert_eq!(diff.matrices, [base, rock]);
    let instance = |id| super::ItemInstance { item: rock, id };
    assert_eq!(diff.instances_added, [instance(3)]);
    assert_eq!(diff.instances_removed, [instance(1)]);
    assert!(diff.lights_added.is_empty() && diff.lights_removed.is_empty());
    assert_eq!(diff.lights_changed.len(), lights, "every bulb turned");
    assert_eq!(list.item(rock).unwrap().ids, [2, 3]);
    // A half turn about Y: the base, one along X, ends at -1.
    let turned = list.item(base).unwrap().matrices[0][3];
    assert!((turned[0] + 1.).abs() < 1e-12, "{turned:?}");

    // Sampling the turning one's `protoIndices`: derived from then on.
    let turning = store.path("/Turning");
    let indices = store.tokens().intern("protoIndices");
    let mut sampling = Transaction::new();
    sampling.set_time_sample(
        EditTarget::for_layer(LayerId(1)).property(layerstack::PropertyPath::new(turning, indices)),
        0.0,
        Value::array(alloc::vec![Value::Int(0)]),
    );
    let applied = live.apply(&mut store, &sampling).unwrap();
    list.apply_changes(&Scene::new(live.stage(), &store), &applied.changes);
    let diff = list.set_time(&Scene::new(live.stage(), &store), Time::at(0.0));
    assert_eq!(diff.work.instancers_rederived, 2);
}

#[test]
fn an_instancer_edit_only_changes_matrices() {
    let (mut fixture, _) = Fixture::new();
    let stones = fixture.item("/World/Stones/Prototypes/Stone");
    let path = fixture.path("/World/Stones");
    let diff = fixture.edit(|edit| {
        PointInstancerEdit::new(edit, path)
            .unwrap()
            .unwrap()
            .set_positions(edit, &[[0.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 2.0, 0.0]]);
    });
    assert_eq!(diff.matrices, [stones]);
    assert!(diff.added.is_empty() && diff.removed.is_empty() && diff.rebound.is_empty());
    assert!(diff.buffers_added.is_empty() && diff.refilled.is_empty());
    assert_eq!(diff.work.triangulations + diff.work.tessellations, 0);
    assert_eq!(diff.work.items_read, 1);
    assert_eq!(diff.work.matrices_computed, 3);
    let item = fixture.list.item(stones).unwrap();
    assert_eq!(item.matrices[2][3], [0.0, 2.0, 0.0, 1.0]);
    // Hiding one instance drops its matrix.
    let diff = fixture.edit(|edit| {
        PointInstancerEdit::new(edit, path)
            .unwrap()
            .unwrap()
            .make_invisible(edit, &[1])
            .unwrap();
    });
    assert_eq!(diff.matrices, [stones]);
    assert!(diff.visibility.is_empty());
    assert_eq!(
        diff.instances_removed,
        [super::ItemInstance {
            item: stones,
            id: 1
        }]
    );
    assert!(diff.instances_added.is_empty());
    assert_eq!(fixture.list.item(stones).unwrap().ids, [0, 2]);
}

#[test]
fn moving_an_instance_recomputes_its_groups_matrices_only() {
    let (mut fixture, _) = Fixture::new();
    let post = fixture.item("/World/Beacons/North/Post");
    let bulb = fixture.item("/World/Beacons/North/Bulb");
    let north = fixture.path("/World/Beacons/North");
    let diff = fixture.edit(|edit| {
        PrimEdit::from_path_unchecked(north)
            .write_value(edit, "xformOp:translate", Value::Vec3d([5.0, 0.0, 0.0]))
            .unwrap();
    });
    let mut expected = [post, bulb];
    expected.sort();
    assert_eq!(diff.matrices, expected);
    assert!(diff.visibility.is_empty() && diff.rebound.is_empty());
    assert_eq!(diff.work.triangulations + diff.work.tessellations, 0);
    assert_eq!(diff.work.items_read, 2);
    assert_eq!(diff.work.local_transforms, 1, "the north beacon's alone");
    assert_eq!(
        fixture.list.item(post).unwrap().matrices[0][3],
        [5.0, 0.0, 0.0, 1.0]
    );
}

#[test]
fn binding_a_material_to_one_instance_splits_its_groups() {
    let (mut fixture, _) = Fixture::new();
    let post = fixture.item("/World/Beacons/North/Post");
    let bulb = fixture.item("/World/Beacons/North/Bulb");
    let south = fixture.path("/World/Beacons/South");
    let red = fixture.path("/Looks/Red");
    let diff = fixture.edit(|edit| {
        MaterialBindingApi::apply(edit, south)
            .unwrap()
            .bind(edit, red, None, &MaterialPurpose::All)
            .unwrap();
    });
    // The north beacon's groups keep only it; the south beacon's post
    // and bulb are new groups bound to red, drawing the same buffers.
    let mut moved = [post, bulb];
    moved.sort();
    assert_eq!(diff.matrices, moved);
    assert_eq!(diff.added.len(), 2);
    assert!(diff.buffers_added.is_empty() && diff.freed.is_empty());
    assert_eq!(diff.work.triangulations + diff.work.tessellations, 0);
    for id in &diff.added {
        let item = fixture.list.item(*id).unwrap();
        assert_eq!(item.material, Some(red));
        assert_eq!(item.instances.len(), 1);
        assert!(
            fixture
                .list
                .items()
                .any(|other| other.id != *id && other.buffer == item.buffer)
        );
    }
    assert_eq!(fixture.list.item(post).unwrap().instances.len(), 1);
}

#[test]
fn hiding_a_prim_keeps_its_buffer_and_lists_its_visibility() {
    let (mut fixture, _) = Fixture::new();
    let pebble = fixture.item("/World/Rocks/Pebble");
    let rocks = fixture.path("/World/Rocks");
    let invisible = fixture.store.tokens().intern("invisible");
    let diff = fixture.edit(|edit| {
        PrimEdit::from_path_unchecked(rocks)
            .write_value(edit, "visibility", Value::Token(invisible))
            .unwrap();
    });
    // Everything under the rocks: the rock, the pebble and the stone.
    assert_eq!(diff.visibility.len(), 3);
    assert_eq!(diff.matrices, diff.visibility);
    assert!(diff.freed.is_empty());
    assert!(fixture.list.item(pebble).unwrap().hidden());
    assert_eq!(diff.work.triangulations + diff.work.tessellations, 0);
    assert_eq!(diff.work.items_untouched, 3);
}

#[test]
fn authoring_double_sided_reads_the_item_again_without_its_buffer() {
    let (mut fixture, _) = Fixture::new();
    let pebble = fixture.item("/World/Rocks/Pebble");
    let path = fixture.path("/World/Rocks/Pebble");
    assert!(
        !fixture.list.item(pebble).unwrap().double_sided,
        "unauthored: one-sided"
    );
    let diff = fixture.edit(|edit| {
        PrimEdit::from_path_unchecked(path)
            .write_value(edit, "doubleSided", Value::Bool(true))
            .unwrap();
    });
    assert!(fixture.list.item(pebble).unwrap().double_sided);
    // Reported as a change of how its material draws it; the
    // tessellation stays.
    assert_eq!(diff.materials, [pebble]);
    assert!(diff.rebound.is_empty() && diff.buffers_added.is_empty());
    assert_eq!(diff.work.triangulations + diff.work.tessellations, 0);
}

#[test]
fn a_resync_rebuilds_only_its_subtree() {
    let (mut fixture, _) = Fixture::new();
    let rocks = fixture.path("/World/Rocks");
    let before: Vec<ItemId> = fixture.list.items().map(|item| item.id).collect();
    let mut off = Transaction::new();
    off.set_active(EditTarget::for_layer(LayerId(1)).prim(rocks), false);
    let applied = fixture.live.apply(&mut fixture.store, &off).unwrap();
    assert_eq!(applied.changes.resynced, [rocks]);
    let scene = Scene::new(fixture.live.stage(), &fixture.store);
    let diff = fixture.list.apply_changes(&scene, &applied.changes);
    // The rock, the pebble and the stone are gone with their buffers
    // (the mesh's and the shared sphere's); the rest is untouched.
    assert_eq!(diff.removed.len(), 3);
    assert_eq!(diff.freed.len(), 2);
    assert_eq!(diff.work.items_untouched, 3);
    assert_eq!(fixture.list.len(), 3);
    let diff = fixture.apply(&applied.inverse);
    assert_eq!(diff.added.len(), 3);
    assert_eq!(diff.work.triangulations, 1);
    assert_eq!(diff.work.tessellations, 1);
    assert_eq!(diff.work.items_untouched, 3);
    // Items read again keep nothing of the old ones' ids.
    assert!(diff.added.iter().all(|id| !before.contains(id)));
}

#[test]
fn a_points_edit_refills_and_a_topology_edit_plans_again() {
    let (mut fixture, _) = Fixture::new();
    let rock = fixture.path("/World/Rocks/Rock");
    let buffer = fixture
        .list
        .item(fixture.item("/World/Rocks/Rock"))
        .unwrap()
        .buffer;
    let diff = fixture.edit(|edit| {
        MeshEdit::new(edit, rock).unwrap().unwrap().set_points_at(
            edit,
            1.0,
            &[
                [0.0, 0.0, 0.0],
                [2.0, 0.0, 0.0],
                [2.0, 2.0, 0.0],
                [0.0, 2.0, 0.0],
            ],
        );
    });
    assert_eq!(diff.refilled, [buffer]);
    assert_eq!(diff.work.triangulations, 0);
    assert_eq!(diff.work.items_read, 1);
    let diff = fixture.edit(|edit| {
        MeshEdit::new(edit, rock)
            .unwrap()
            .unwrap()
            .set_face_vertex_indices(edit, &[3, 2, 1, 0]);
    });
    assert_eq!(diff.rebuilt, [buffer]);
    assert!(diff.refilled.is_empty());
    assert_eq!(diff.work.triangulations, 1);
    assert_eq!(fixture.list.buffers(buffer).unwrap().revision, 2);
}

const CURVES: &str = r#"#usda 1.0
def Xform "World" {
    def BasisCurves "Path" {
        uniform token type = "cubic"
        uniform token basis = "catmullRom"
        int[] curveVertexCounts = [5]
        point3f[] points.timeSamples = {
            1: [(0, 0, 0), (1, 0, 0), (2, 0, 1), (3, 0, 1), (4, 0, 0)],
            2: [(0, 1, 0), (1, 1, 0), (2, 1, 1), (3, 1, 1), (4, 1, 0)],
        }
        float[] widths = [0.25] (interpolation = "constant")
        color3f[] primvars:displayColor = [(0.5, 0.25, 0)]
    }
    def Points "Sparks" {
        point3f[] points = [(0, 2, 0), (1, 2, 0), (2, 2, 0)]
        float[] widths = [0.1, 0.2, 0.3]
        int64[] ids = [7, 8, 9]
    }
}
"#;

#[test]
fn curves_and_points_refill_for_values_and_lay_out_again_for_topology() {
    use crate::{CurveBasis, CurveEvaluation, CurveType, CurveWrap};
    use layerstack_schemas::usd_geom::{BasisCurvesBasis, BasisCurvesEdit, PointsEdit};

    let (mut store, mut live) = compose(CURVES);
    let mut list = DrawList::new(DrawOptions {
        time: Time::at(1.0),
        ..DrawOptions::default()
    });
    let diff = list.refresh(&Scene::new(live.stage(), &store));
    assert_eq!(diff.added.len(), 2);
    assert_eq!(diff.work.curves_laid_out, 1);
    assert_eq!(diff.work.points_rebuilt, 1);
    let path = store.path("/World/Path");
    let sparks = store.path("/World/Sparks");
    let buffer_of =
        |list: &DrawList, prim| list.items().find(|item| item.prim == prim).unwrap().buffer;
    let (path_buffer, sparks_buffer) = (buffer_of(&list, path), buffer_of(&list, sparks));
    let report = list
        .buffers(path_buffer)
        .unwrap()
        .curves_report()
        .unwrap()
        .clone();
    assert_eq!(report.segments, [2]);
    assert_eq!(
        report.evaluation,
        CurveEvaluation::Basis {
            curve_type: CurveType::Cubic,
            basis: Some(CurveBasis::CatmullRom),
            wrap: CurveWrap::Nonperiodic,
        }
    );
    let points = list
        .buffers(sparks_buffer)
        .unwrap()
        .points
        .as_ref()
        .unwrap();
    assert_eq!(points.ids, [7, 8, 9]);
    assert_eq!(points.widths, [0.1, 0.2, 0.3]);

    fn apply(
        store: &mut InMemoryStore,
        live: &mut LiveStage,
        list: &mut DrawList,
        author: &dyn Fn(&mut SchemaEdit<'_>),
    ) -> DrawDiff {
        let mut edit =
            SchemaEdit::new(live.stage(), store, EditTarget::for_layer(LayerId(1))).unwrap();
        author(&mut edit);
        let transaction = edit.finish();
        let applied = live.apply(store, &transaction).unwrap();
        list.apply_changes(&Scene::new(live.stage(), store), &applied.changes)
    }
    // New widths: the kept plan refills.
    let diff = apply(&mut store, &mut live, &mut list, &|edit| {
        BasisCurvesEdit::new(edit, path)
            .unwrap()
            .unwrap()
            .set_widths(edit, &[0.5]);
    });
    assert_eq!(diff.refilled, [path_buffer]);
    assert_eq!(diff.work.curves_refilled, 1);
    assert_eq!(diff.work.curves_laid_out, 0);
    assert_eq!(diff.work.items_read, 1);
    // A new basis: laid out again, that buffer alone.
    let diff = apply(&mut store, &mut live, &mut list, &|edit| {
        BasisCurvesEdit::new(edit, path)
            .unwrap()
            .unwrap()
            .set_basis(edit, BasisCurvesBasis::Bspline);
    });
    assert_eq!(diff.rebuilt, [path_buffer]);
    assert!(diff.refilled.is_empty());
    assert_eq!(diff.work.curves_laid_out, 1);
    // B-spline, 5 vertices: 2 segments too, now through no vertex.
    let curves = list.buffers(path_buffer).unwrap().curves.as_ref().unwrap();
    assert_eq!(curves.report.segments, [2]);
    assert_ne!(curves.positions[0], [1.0, 0.0, 0.0]);
    // Moved points, as many: refilled.
    let diff = apply(&mut store, &mut live, &mut list, &|edit| {
        PointsEdit::new(edit, sparks)
            .unwrap()
            .unwrap()
            .set_points(edit, &[[0.0, 3.0, 0.0], [1.0, 3.0, 0.0], [2.0, 3.0, 0.0]]);
    });
    assert_eq!(diff.refilled, [sparks_buffer]);
    assert_eq!(diff.work.points_refilled, 1);
    // A point fewer: read anew.
    let diff = apply(&mut store, &mut live, &mut list, &|edit| {
        PointsEdit::new(edit, sparks)
            .unwrap()
            .unwrap()
            .set_points(edit, &[[0.0, 3.0, 0.0], [1.0, 3.0, 0.0]]);
    });
    assert_eq!(diff.rebuilt, [sparks_buffer]);
    assert_eq!(diff.work.points_rebuilt, 1);
    // The ids no longer match the points: dropped, and reported.
    let points = list
        .buffers(sparks_buffer)
        .unwrap()
        .points_report()
        .unwrap();
    assert!(matches!(points.ids, crate::ChannelState::Dropped(_)));
    // Time: the path's points are sampled, the sparks' are not.
    let diff = list.set_time(&Scene::new(live.stage(), &store), Time::at(2.0));
    assert_eq!(diff.refilled, [path_buffer]);
    assert_eq!(diff.work.items_read, 1);
    assert_eq!(diff.work.items_time_invariant, 1);
}

#[test]
fn removing_and_reactivating_a_mesh_prunes_and_restores_its_dependencies() {
    let (mut fixture, initial) = Fixture::new();
    let path = fixture.path("/World/Rocks/Rock");
    let before = fixture.item("/World/Rocks/Rock");
    for active in [false, true] {
        let mut tx = Transaction::new();
        tx.set_active(EditTarget::for_layer(LayerId(1)).prim(path), active);
        let diff = fixture.apply(&tx);
        if active {
            assert_eq!(diff.work.dependency_edges, initial.work.dependency_edges);
            assert_eq!(diff.added, [fixture.item("/World/Rocks/Rock")]);
        } else {
            assert_eq!(diff.removed, [before]);
            assert!(diff.work.dependency_edges < initial.work.dependency_edges);
            assert!(!fixture.list.animated.contains(&before));
        }
    }
    let scene = Scene::new(fixture.live.stage(), &fixture.store);
    let diff = fixture.list.set_time(&scene, Time::at(2.0));
    assert_eq!(diff.work.refills, 1);
}

#[test]
fn an_unrequested_channel_never_visits_the_mesh() {
    let (store, live) = compose(UV_SETS);
    let mut list = DrawList::new(DrawOptions::default());
    list.refresh(&Scene::new(live.stage(), &store));
    let property = store.property_path("/Plate.primvars:unused");
    let mut changes = layerstack::Changes::default();
    changes.resynced_properties.push(property);
    let diff = list.apply_changes(&Scene::new(live.stage(), &store), &changes);
    assert!(diff.is_empty());
    assert_eq!(diff.work.channel_lookups, 1);
    assert_eq!(diff.work.dependency_visits, 0);
    assert_eq!(diff.work.items_read, 0);
}

#[test]
fn face_varying_normals_and_colors_can_split_and_rejoin_without_triangulation() {
    for name in ["normals", "primvars:displayColor"] {
        let ty = if name == "normals" {
            "normal3f[]"
        } else {
            "color3f[]"
        };
        let text = alloc::format!(
            r#"#usda 1.0
def Mesh "Plate" {{
    int[] faceVertexCounts = [3,3]
    int[] faceVertexIndices = [0,1,2,0,2,3]
    point3f[] points = [(0,0,0),(1,0,0),(1,1,0),(0,1,0)]
    {ty} {name} = [(0,0,1),(0,0,1),(0,0,1),(0,0,1),(0,0,1),(0,0,1)] (
        interpolation = "faceVarying"
    )
}}"#
        );
        let (mut store, mut live) = compose(&text);
        let mut list = DrawList::new(DrawOptions::default());
        list.refresh(&Scene::new(live.stage(), &store));
        let key = list.items().next().unwrap().buffer;
        let prop = store.property_path(&alloc::format!("/Plate.{name}"));
        for (value, vertices) in [([1., 0., 0.], 5), ([0., 0., 1.], 4)] {
            let mut values = [[0., 0., 1.]; 6];
            values[4] = value;
            let mut tx = Transaction::new();
            tx.set_default(
                EditTarget::for_layer(LayerId(1)).property(prop),
                layerstack_schemas::value::write_float3_array(&values, store.tokens()),
            );
            let applied = live.apply(&mut store, &tx).unwrap();
            let scene = Scene::new(live.stage(), &store);
            let diff = list.apply_changes(&scene, &applied.changes);
            assert_eq!(diff.work.triangulations, 0);
            assert_eq!(diff.work.repacks, 1);
            assert_eq!(diff.rebuilt, [key]);
            let buffers = &list.buffers(key).unwrap().buffers;
            assert_eq!(buffers.positions.len(), vertices);
            let channel = buffers.colors.as_ref().unwrap_or(&buffers.normals);
            assert_eq!(channel[buffers.indices[2] as usize], [0., 0., 1.]);
            assert_eq!(channel[buffers.indices[4] as usize], value);
        }
    }
}

const FIELDS: &str = include_str!("../../tests/data/fields.usda");

#[test]
fn overlays_share_triangles_with_the_preview_and_follow_index_edits() {
    use crate::{PrimvarIndex, VertexLayout};
    use layerstack::TypedArray;
    let (mut store, mut live) = compose(FIELDS);
    let scene = Scene::new(live.stage(), &store);
    let mut fields = PrimvarIndex::new(Time::Default);
    let plate = store.path("/World/Plate");
    let field = fields.watch(&scene, plate, "heat").unwrap();
    assert_eq!(fields.watch(&scene, plate, "primvars:heat").unwrap(), field);
    assert!(fields.watch(&scene, plate, "heat:indices").is_err());
    let mut preview = DrawList::new(DrawOptions::default());
    preview.refresh(&scene);
    let key = preview.items().next().unwrap().buffer;
    let indices = store.property_path("/World/Plate.primvars:heat:indices");
    let mut overlay = VertexLayout::default();
    let target = EditTarget::for_layer(LayerId(1));
    for (index, vertices) in [(4, 5), (12, 0), (2, 4)] {
        let mut tx = Transaction::new();
        tx.set_default(
            target.property(indices),
            Value::from(alloc::vec![0_i32, 1, 2, 0, index, 3]),
        );
        let applied = live.apply(&mut store, &tx).unwrap();
        let scene = Scene::new(live.stage(), &store);
        let diff = preview.apply_changes(&scene, &applied.changes);
        assert!(diff.is_empty());
        assert_eq!(diff.work.dependency_visits, 0);
        let update = fields.apply_changes(&scene, &applied.changes);
        assert_eq!(update.dirtied, [field]);
        let mesh = preview.buffers(key).unwrap();
        assert_eq!(mesh.buffers.positions.len(), 4);
        assert_eq!(mesh.revision, 0);
        let surface = mesh.surface().unwrap();
        if index == 12 {
            assert!(fields.sample(field).is_err());
            continue;
        }
        let sample = fields
            .sample(field)
            .unwrap()
            .unwrap()
            .channel(TypedArray::as_float)
            .unwrap();
        let heat = surface.sampler(sample).unwrap();
        surface.pack_by(&mut overlay, |c| heat(c).to_bits());
        assert_eq!(overlay.vertices.len(), vertices);
        let flat = PrimView::new(scene, plate)
            .find_primvar_with_inheritance("heat")
            .unwrap()
            .compute_flattened(Time::Default)
            .unwrap()
            .unwrap();
        let expected = flat
            .array_ref()
            .unwrap()
            .typed()
            .unwrap()
            .as_float()
            .unwrap();
        for (i, c) in surface.corners().enumerate() {
            let v = overlay.vertices[overlay.indices[i] as usize];
            assert_eq!(v.point, c.point);
            assert_eq!(*heat(v), expected[c.corner as usize]);
        }
    }
    let scene = Scene::new(live.stage(), &store);
    assert!(fields.unwatch(&scene, field));
    assert_eq!(fields.dependency_edges(), 0);
}

#[test]
fn inherited_fields_follow_overrides_blocks_missing_values_and_time() {
    use crate::PrimvarIndex;
    use layerstack::TypedArray;
    let (mut store, mut live) = compose(FIELDS);
    let scene = Scene::new(live.stage(), &store);
    let mut fields = PrimvarIndex::new(Time::Default);
    let plate = store.path("/World/Plate");
    let gain = fields.watch(&scene, plate, "gain").unwrap();
    let sibling = fields
        .watch(&scene, store.path("/World/Sibling"), "gain")
        .unwrap();
    let outside = fields
        .watch(&scene, store.path("/Outside"), "gain")
        .unwrap();
    assert!(fields.sample(outside).unwrap().is_none());
    let parent = store.property_path("/World.primvars:gain");
    assert_eq!(fields.sample(gain).unwrap().unwrap().source, parent);
    let pulse = fields.watch(&scene, plate, "pulse").unwrap();
    assert!(fields.sample(pulse).unwrap().is_none());
    fields.set_time(&scene, Time::at(1.));
    assert_eq!(fields.set_time(&scene, Time::at(2.)).dirtied, [pulse]);
    assert_eq!(
        fields
            .sample(pulse)
            .unwrap()
            .unwrap()
            .channel(TypedArray::as_float)
            .unwrap()
            .values,
        [4.]
    );
    let target = EditTarget::for_layer(LayerId(1));
    let mut tx = Transaction::new();
    tx.set_default(target.property(parent), Value::from(alloc::vec![5.0_f32]));
    let applied = live.apply(&mut store, &tx).unwrap();
    let scene = Scene::new(live.stage(), &store);
    let changed = fields.apply_changes(&scene, &applied.changes).dirtied;
    assert_eq!(changed.len(), 2);
    assert!(changed.contains(&gain) && changed.contains(&sibling));
    for block in [false, true] {
        let mut tx = Transaction::new();
        if block {
            tx.block_attribute(target.property(gain));
        } else {
            tx.set_default(target.property(gain), Value::from(alloc::vec![8.0_f32]));
        }
        let applied = live.apply(&mut store, &tx).unwrap();
        let scene = Scene::new(live.stage(), &store);
        assert_eq!(
            fields.apply_changes(&scene, &applied.changes).dirtied,
            [gain]
        );
        let sample = fields.sample(gain).unwrap().unwrap();
        assert_eq!(sample.source, if block { parent } else { gain });
        assert_eq!(
            sample.channel(TypedArray::as_float).unwrap().values,
            [if block { 5. } else { 8. }]
        );
    }
}

#[test]
fn fields_follow_a_deleted_and_recreated_prim_and_skip_unwatched_names() {
    let (mut store, mut live) = compose(FIELDS);
    let scene = Scene::new(live.stage(), &store);
    let mut fields = crate::PrimvarIndex::new(Time::Default);
    let plate = store.path("/World/Plate");
    let heat = fields.watch(&scene, plate, "heat").unwrap();
    let mut tx = Transaction::new();
    let target = EditTarget::for_layer(LayerId(1));
    tx.set_default(
        target.property(store.property_path("/World.primvars:gain")),
        Value::from(alloc::vec![5.0_f32]),
    );
    let applied = live.apply(&mut store, &tx).unwrap();
    let update = fields.apply_changes(&Scene::new(live.stage(), &store), &applied.changes);
    assert_eq!(update.dependency_visits, 0);
    assert!(update.dirtied.is_empty());
    for active in [false, true] {
        let mut tx = Transaction::new();
        tx.set_active(target.prim(store.path("/World")), active);
        let applied = live.apply(&mut store, &tx).unwrap();
        let scene = Scene::new(live.stage(), &store);
        assert_eq!(
            fields.apply_changes(&scene, &applied.changes).dirtied,
            [heat]
        );
        assert_eq!(fields.sample(heat).unwrap().is_some(), active);
    }
}

const VISIBILITY_SCENE: &str = r#"#usda 1.0
def Xform "Set" (
    prepend apiSchemas = ["VisibilityAPI"]
) {
    uniform token purpose = "proxy"
    token proxyVisibility = "invisible"
    token visibility.timeSamples = { 1: "inherited", 2: "invisible" }
    def Scope "Props" {
        def Cube "A" {
            double size = 1
        }
        def Cube "B" (
            prepend apiSchemas = ["VisibilityAPI"]
        ) {
            token proxyVisibility = "visible"
        }
    }
}
def Cube "Outside" {}
"#;

#[test]
fn selected_visibility_shares_ancestors_and_agrees_with_the_schema() {
    use layerstack_schemas::Visibility;
    use layerstack_schemas::usd_geom::{Imageable, ImageablePurpose};
    let (store, live) = compose(VISIBILITY_SCENE);
    let scene = Scene::new(live.stage(), &store);
    let (a, b, other) = (
        store.path("/Set/Props/A"),
        store.path("/Set/Props/B"),
        store.path("/Outside"),
    );
    let mut index = crate::VisibilityIndex::new(Time::at(1.));
    let initial = index.watch(&scene, [a, b, other, b]);
    assert_eq!(initial.changed.len(), 3);
    assert_eq!(initial.reads, 5);
    assert_eq!(index.watch(&scene, [a]).reads, 0);
    let proxy = ImageablePurpose::Proxy;
    assert_eq!(
        index.sample(a).unwrap().effective(&proxy),
        Visibility::Invisible
    );
    assert_eq!(
        index.sample(b).unwrap().effective(&proxy),
        Visibility::Visible
    );
    assert!(index.sample(a).unwrap().shown(&super::Purposes::default()));
    for time in [Time::at(2.), Time::at(3.), Time::Default, Time::at(1.)] {
        let update = index.set_time(&scene, time);
        assert_eq!(update.reads, 4, "the static sibling is never revisited");
        if time == Time::at(2.) {
            assert_eq!(update.changed.len(), 2);
            assert_eq!(
                index.sample(a).unwrap().invisible_at,
                Some(store.path("/Set"))
            );
        }
        if time == Time::at(3.) {
            assert!(update.changed.is_empty());
        }
        for path in [a, b, other] {
            let imageable = Imageable::get(&scene, path).unwrap();
            let sample = index.sample(path).unwrap();
            assert_eq!(sample.visibility(), imageable.compute_visibility(time));
            assert_eq!(sample.purpose, imageable.compute_purpose_info());
            for purpose in [
                &proxy,
                &ImageablePurpose::Guide,
                &ImageablePurpose::Render,
                &ImageablePurpose::Default,
            ] {
                assert_eq!(
                    sample.effective(purpose),
                    imageable.compute_effective_visibility(purpose, time)
                );
            }
        }
    }
    for path in [a, b, other] {
        assert!(index.unwatch(&scene, path));
    }
    assert_eq!(index.dependency_edges(), 0);
}

#[test]
fn a_single_purpose_visibility_sample_only_reaches_its_own_readers() {
    use layerstack_schemas::Visibility;
    use layerstack_schemas::usd_geom::ImageablePurpose;
    let (store, live) = compose(
        r#"#usda 1.0
def Cube "Guide" (
    prepend apiSchemas = ["VisibilityAPI"]
) {
    token guideVisibility.timeSamples = { 1: "visible" }
}
def Cube "Static" {}
"#,
    );
    let scene = Scene::new(live.stage(), &store);
    let mut index = crate::VisibilityIndex::new(Time::Default);
    let guide = store.path("/Guide");
    index.watch(&scene, [guide, store.path("/Static")]);
    let before = index.sample(guide).unwrap();
    assert!(before.might_vary());
    assert!(!before.visibility_might_vary());
    let purpose = ImageablePurpose::Guide;
    assert_eq!(before.effective(&purpose), Visibility::Invisible);
    let update = index.set_time(&scene, Time::at(1.));
    assert_eq!(update.changed, [guide]);
    assert_eq!(update.reads, 1);
    assert_eq!(
        index.sample(guide).unwrap().effective(&purpose),
        Visibility::Visible
    );
    assert_eq!(index.set_time(&scene, Time::Default).changed, [guide]);
}

#[test]
fn selected_visibility_routes_changes_and_tracks_missing_paths() {
    let (mut store, mut live) = compose(VISIBILITY_SCENE);
    let mut index = crate::VisibilityIndex::new(Time::at(1.));
    let a = store.path("/Set/Props/A");
    let props = store.path("/Set/Props");
    let other = store.path("/Outside");
    let target = EditTarget::for_layer(LayerId(1));
    let scene = Scene::new(live.stage(), &store);
    index.watch(&scene, [a, other]);

    let mut tx = Transaction::new();
    tx.set_default(
        target.property(store.property_path("/Set/Props/A.size")),
        Value::Double(2.),
    );
    let applied = live.apply(&mut store, &tx).unwrap();
    let update = index.apply_changes(&Scene::new(live.stage(), &store), &applied.changes);
    assert_eq!(update, crate::VisibilityUpdate::default());

    let mut tx = Transaction::new();
    tx.set_default(
        target.property(store.property_path("/Set.purpose")),
        Value::Token(store.tokens().intern("render")),
    );
    let applied = live.apply(&mut store, &tx).unwrap();
    let update = index.apply_changes(&Scene::new(live.stage(), &store), &applied.changes);
    assert_eq!(update.changed, [a]);
    assert_eq!(update.reads, 3);
    let sample = index.sample(a).unwrap();
    assert_eq!(sample.purpose.authored_on, Some(store.path("/Set")));
    assert!(!sample.shown(&super::Purposes::default()));

    for active in [false, true] {
        let mut tx = Transaction::new();
        tx.set_active(target.prim(props), active);
        let applied = live.apply(&mut store, &tx).unwrap();
        let scene = Scene::new(live.stage(), &store);
        let update = index.apply_changes(&scene, &applied.changes);
        assert_eq!(update.changed, [a]);
        assert_eq!(index.sample(a).is_some(), active);
        assert!(index.refresh(&scene).changed.is_empty());
    }
}

#[test]
fn local_exclusions_are_batched_nested_and_independent_of_the_stage() {
    let (mut fixture, _) = Fixture::new();
    let root = fixture.path("/World/Rocks");
    let pebble = fixture.path("/World/Rocks/Pebble");
    let id = fixture.item("/World/Rocks/Pebble");
    let scene = Scene::new(fixture.live.stage(), &fixture.store);
    let list = &mut fixture.list;
    let key = list.item(id).unwrap().buffer;
    let hide = list.set_hidden(&scene, [root, pebble, root], true);
    assert_eq!(hide.work.items_read, 3);
    assert_eq!(hide.visibility.len(), 3);
    assert_eq!(hide.work.visibility_reads, 0);
    assert!(hide.freed.is_empty());
    assert_eq!(list.hidden_by(&scene, pebble), Some(pebble));
    assert_eq!(list.set_hidden(&scene, [root], true).work.items_read, 0);
    assert!(list.refresh(&scene).is_empty());
    let restore = list.set_hidden(&scene, [root], false);
    assert_eq!(restore.visibility.len(), 2);
    assert!(list.item(id).unwrap().hidden());
    assert_eq!(
        restore.work.visibility_reads, 4,
        "World and Rocks read once each"
    );
    let mut other = DrawList::new(*list.options());
    other.refresh(&scene);
    assert!(!other.item(id).unwrap().hidden());

    let restore = list.set_hidden(&scene, [pebble], false);
    assert_eq!(restore.visibility, [id]);
    assert_eq!(restore.work.items_read, 1);
    assert_eq!(list.item(id).unwrap().buffer, key);
    assert!(list.hidden_roots().next().is_none());
    assert!(restore.refilled.is_empty() && restore.rebuilt.is_empty());
}

#[test]
fn restoring_a_local_exclusion_respects_current_authored_visibility() {
    let (store, live) = compose(VISIBILITY_SCENE);
    let scene = Scene::new(live.stage(), &store);
    let root = store.path("/Set");
    let mut list = DrawList::new(DrawOptions {
        time: Time::at(1.),
        ..DrawOptions::default()
    });
    list.refresh(&scene);
    assert_eq!(list.set_hidden(&scene, [root], true).visibility.len(), 2);
    assert!(list.set_time(&scene, Time::at(2.)).is_empty());
    assert!(list.set_hidden(&scene, [root], false).is_empty());
    assert_eq!(list.set_time(&scene, Time::at(1.)).visibility.len(), 2);
}

#[test]
fn local_exclusions_select_a_proxy_and_a_point_instancer() {
    let (mut fixture, _) = Fixture::new();
    let north = fixture.path("/World/Beacons/North/Post");
    let south = fixture.path("/World/Beacons/South/Post");
    let stones = fixture.path("/World/Stones");
    let post = fixture.item("/World/Beacons/North/Post");
    let item = fixture.item("/World/Stones/Prototypes/Stone");
    let scene = Scene::new(fixture.live.stage(), &fixture.store);
    let list = &mut fixture.list;
    let hide = list.set_hidden(&scene, [north, stones], true);
    assert_eq!(hide.work.items_read, 2);
    assert_eq!(hide.visibility, [item]);
    assert_eq!(hide.instances_removed.len(), 3);
    assert_eq!(list.item(post).unwrap().instances, [south]);
    assert_eq!(list.item(post).unwrap().matrices[0][3][0], -1.);
    assert!(list.refresh(&scene).is_empty());
    let restore = list.set_hidden(&scene, [north, stones], false);
    assert_eq!(restore.instances_added.len(), 3);
    assert_eq!(list.item(post).unwrap().instances, [north, south]);
}

const BINDINGS: &str = r#"#usda 1.0
def Xform "Set" (
    prepend apiSchemas = ["MaterialBindingAPI"]
) {
    rel material:binding = </Looks/Base>
    rel material:binding:collection:trim = [</Groups.collection:trim>, </Looks/Trim>]
    def Cube "A" {
        double size = 1
    }
    def Cube "B" {}
}
def Scope "Groups" (
    prepend apiSchemas = ["CollectionAPI:trim"]
) {
    rel collection:trim:includes = </Set/A>
    rel choice = </Looks/Base>
}
def Cube "Forward" {
    rel material:binding = </Groups.choice>
}
def Cube "Missing" {
    rel material:binding = </Looks/Later>
}
def Scope "Looks" {
    def Material "Base" {}
    def Material "Trim" {}
    def Scope "Later" {}
}
"#;

#[test]
fn retained_bindings_follow_indirect_edits_and_unresolved_targets() {
    use layerstack_schemas::BindingOptions;
    let (mut store, mut live) = compose(BINDINGS);
    let a = store.path("/Set/A");
    let b = store.path("/Set/B");
    let forward = store.path("/Forward");
    let missing = store.path("/Missing");
    let later = store.path("/Looks/Later");
    let trim = store.path("/Looks/Trim");
    let base = store.path("/Looks/Base");
    let mut index = crate::BindingIndex::new(MaterialPurpose::Preview, BindingOptions::default());
    let scene = Scene::new(live.stage(), &store);
    let paths = [a, b, forward, missing];
    let mut list = DrawList::new(DrawOptions::default());
    assert_eq!(list.refresh(&scene).work.binding_evaluations, 4);
    let initial = index.watch(&scene, paths);
    assert_eq!(initial.evaluated, 4);
    assert_eq!(initial.inputs_read, 5, "read the shared parent once");
    assert_eq!(initial.queries_computed, 1);
    assert_eq!(index.watch(&scene, paths).evaluated, 0);
    assert_eq!(index.sample(a).unwrap().material, Some(trim));
    assert_eq!(index.sample(b).unwrap().material, Some(base));
    assert_eq!(index.sample(forward).unwrap().material, Some(base));
    let unresolved = index.sample(missing).unwrap();
    assert_eq!(unresolved.material, None);
    assert_eq!(unresolved.binding.as_ref().unwrap().target, later);

    let target = EditTarget::for_layer(LayerId(1));
    let mut size = Transaction::new();
    size.set_default(
        target.property(store.property_path("/Set/A.size")),
        Value::Double(3.),
    );
    let edit = live.apply(&mut store, &size).unwrap();
    assert_eq!(
        index.apply_changes(&Scene::new(live.stage(), &store), &edit.changes),
        crate::BindingUpdate::default()
    );

    assert_eq!(
        list.apply_changes(&Scene::new(live.stage(), &store), &edit.changes)
            .work
            .binding_evaluations,
        0
    );

    for (property, destination, expected) in [
        ("/Groups.collection:trim:includes", b, alloc::vec![a, b]),
        ("/Groups.choice", trim, alloc::vec![forward]),
        ("/Set.material:binding", trim, alloc::vec![a]),
    ] {
        let mut tx = Transaction::new();
        tx.set_targets(
            target.property(store.property_path(property)),
            layerstack::ListOp::explicit(alloc::vec![layerstack::TargetPath::Prim(destination)]),
        );
        let edit = live.apply(&mut store, &tx).unwrap();
        let scene = Scene::new(live.stage(), &store);
        let update = index.apply_changes(&scene, &edit.changes);
        let diff = list.apply_changes(&scene, &edit.changes);
        assert_eq!(diff.work.triangulations, 0);
        assert_eq!(update.changed, expected, "{property}");
        for path in paths {
            let fresh = PrimView::new(scene, path)
                .compute_bound_material(&MaterialPurpose::Preview, BindingOptions::default());
            assert_eq!(index.sample(path), Some(&fresh));
            assert_eq!(
                list.items()
                    .find(|item| item.prim == path)
                    .unwrap()
                    .material,
                fresh.material,
                "{property}"
            );
        }
    }

    let mut tx = Transaction::new();
    tx.set_type_name(target.prim(later), store.tokens().intern("Material"));
    let edit = live.apply(&mut store, &tx).unwrap();
    let scene = Scene::new(live.stage(), &store);
    assert_eq!(
        index.apply_changes(&scene, &edit.changes).changed,
        [missing]
    );
    assert_eq!(index.sample(missing).unwrap().material, Some(later));
    list.apply_changes(&scene, &edit.changes);
    assert_eq!(
        list.items()
            .find(|item| item.prim == missing)
            .unwrap()
            .material,
        Some(later)
    );
    for path in paths {
        assert!(index.unwatch(&scene, path));
    }
    assert_eq!(index.dependency_edges(), 0);
}

const PROXY_FIELDS: &str = r#"#usda 1.0
def Xform "World" {
    color3f[] primvars:displayColor = [(1,0,0)]
    float[] primvars:heat = [4,9]
    int[] primvars:heat:indices = [1]
    def Xform "Left" (
        instanceable = true
        prepend references = </Part>
    ) {}
    def Xform "Right" (
        instanceable = true
        prepend references = </Part>
    ) {
        color3f[] primvars:displayColor
        float[] primvars:heat = [7]
    }
}
class Xform "Part" {
    def Mesh "Tile" {
        int[] faceVertexCounts = [3]
        int[] faceVertexIndices = [0,1,2]
        point3f[] points = [(0,0,0),(1,0,0),(0,1,0)]
    }
}
"#;

#[test]
fn inherited_instance_sources_split_and_reunite_draw_groups() {
    let (mut store, mut live) = compose(PROXY_FIELDS);
    let left = store.path("/World/Left/Tile");
    let right = store.path("/World/Right/Tile");
    let scene = Scene::new(live.stage(), &store);
    let mut list = DrawList::new(DrawOptions::default());
    list.refresh(&scene);
    let mut fields = crate::PrimvarIndex::new(Time::Default);
    for proxy in &list.items().next().unwrap().instances {
        let key = fields.watch(&scene, *proxy, "heat").unwrap();
        let sample = fields.sample(key).unwrap().unwrap();
        let path = if *proxy == left {
            "/World.primvars:heat"
        } else {
            "/World/Right.primvars:heat"
        };
        assert_eq!(sample.source, store.property_path(path));
    }
    assert_eq!(list.items().next().unwrap().instances, [left, right]);
    let prop = store.property_path("/World/Right.primvars:displayColor");
    for override_color in [Some([0., 1., 0.]), Some([0., 0., 1.]), None] {
        let mut tx = Transaction::new();
        let at = EditTarget::for_layer(LayerId(1)).property(prop);
        if let Some(color) = override_color {
            tx.set_default(
                at,
                layerstack_schemas::value::write_float3_array(&[color], store.tokens()),
            );
        } else {
            tx.clear_default(at);
        }
        let edit = live.apply(&mut store, &tx).unwrap();
        let scene = Scene::new(live.stage(), &store);
        list.apply_changes(&scene, &edit.changes);
        let mut fresh = DrawList::new(DrawOptions::default());
        fresh.refresh(&scene);
        for draws in [&list, &fresh] {
            assert_eq!(
                draws.items().count(),
                1 + usize::from(override_color.is_some())
            );
            for proxy in [left, right] {
                let item = draws
                    .items()
                    .find(|item| item.instances.contains(&proxy))
                    .unwrap();
                let colors = draws
                    .buffers(item.buffer)
                    .unwrap()
                    .buffers
                    .colors
                    .as_ref()
                    .unwrap();
                let expected = if proxy == right {
                    override_color.unwrap_or([1., 0., 0.])
                } else {
                    [1., 0., 0.]
                };
                assert_eq!(colors, &[expected; 3]);
            }
        }
    }
}

#[test]
fn inherited_display_samples_animate_even_on_static_proxies() {
    let text = PROXY_FIELDS.replace(
        "primvars:displayColor = [(1,0,0)]",
        "primvars:displayColor.timeSamples = { 1: [(1,0,0)], 2: [(0,1,0)] }",
    );
    let (store, live) = compose(&text);
    let scene = Scene::new(live.stage(), &store);
    let mut list = DrawList::new(DrawOptions {
        time: Time::at(1.),
        ..DrawOptions::default()
    });
    list.refresh(&scene);
    let diff = list.set_time(&scene, Time::at(2.));
    assert_eq!(diff.work.triangulations, 0);
    let item = list.items().next().unwrap();
    assert_eq!(item.instances.len(), 2);
    assert_eq!(
        list.buffers(item.buffer)
            .unwrap()
            .buffers
            .colors
            .as_ref()
            .unwrap(),
        &[[0., 1., 0.]; 3]
    );
}
