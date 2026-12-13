# Using Layerstack from another language

The [native guide](../layerstack_ffi/) covers building the C library and running
C#, Python and C programs. The [TypeScript package](../packages/layerstack/)
runs on Wasm. Start with the [market walkthrough](examples/) to create and
inspect a scene.

## Author with the schema

Use the generated editor when you know the USD type. The editor supplies
the property name, value type and role. A camera inherits `visibility` and
`translate`, and a light's `intensity` writes `inputs:intensity`.

```csharp
using var edit = stage.Edit();
var camera = edit.DefineCamera("/Shot/Cam");
camera.ClippingRange.Set(0.1f, 1000f);
camera.FocalLength.Set(35, time: 12);
edit.DefineDistantLight("/Shot/Fill").Intensity.Set(2);
using var receipt = edit.Commit();
```

```python
with stage.transaction() as edit:
    camera = edit.define_camera("/Shot/Cam")
    camera.clipping_range.set((0.1, 1000))
    camera.focal_length.set(35, time=12)
    edit.define_distant_light("/Shot/Fill").intensity.set(2)
```

```ts
using edit = stage.edit();
const camera = edit.defineCamera("/Shot/Cam");
camera.clippingRange.set([0.1, 1000]);
camera.focalLength.set(35, 12);
edit.defineDistantLight("/Shot/Fill").intensity.set(2);
using receipt = edit.commit();
```

For an existing camera, use `edit.Camera(path)` or `edit.camera(path)`.
This binds a path without writing a type opinion or reading pending changes.
The stage checks the actual property declarations at commit. An editor
belongs to one session. Python's `transaction()` commits on normal exit and
discards on an exception. Keep using `with stage.edit() as edit` and
`with edit.commit() as receipt` to retain the undo receipt or discard a batch
by leaving it uncommitted.

Apply a schema and edit its properties through the returned editor. For
example, `shot.ApplyCollection("subjects").Includes.SetTargets("/Plate")`
writes the relationship `collection:subjects:includes`. See the executable
[shot](examples/CameraMove/Program.cs) and [skeleton](examples/AnimateFin/Program.cs)
examples for collections, skinning and blend shapes.

Use C# spans of `Vector3` for three-component float arrays. Python accepts
a sequence of values (one tuple per vector), a packed `array` in native
storage or a matching `NumericValue`. TypeScript accepts tuples and packed
typed arrays. Matrices are row-major and quaternions use X, Y, Z, W order.
For half floats Python accepts ordinary numbers or packed `array("H")`
bits. TypeScript accepts numbers or raw bits in a `Uint16Array`.

The generator covers concrete types and single- and multiple-apply API
schemas. Generic edits remain available for custom schemas, dynamic names
and values outside the shared setters. These include opaque properties,
path expressions and string arrays. Use the primvar helpers when authoring
interpolation, element size or indices.

### Regeneration and compatibility

Run `python3 bindings/generate.py` after refreshing the OpenUSD registry
fixture. Conformance tests compare that registry with the Rust schemas.
`python3 bindings/generate.py --check` runs in the native binding tests.
The adapters still use the existing native C and Wasm edit operations.
Existing source calls remain valid. Rebuild C# clients because the mesh,
Xform, material and shader factories now return subclasses of `PrimEdit`.

## Temporary edits and custom types

Keep preview changes separate from the asset. An anonymous session is
stronger than the root and lives as long as the stage. Each edit chooses
its own target, so there is no global target to restore.

```csharp
using var stage = Stage.Open("set.usda", new StageOptions(Session: true,
    Schemas: new Dictionary<string, string> { ["Panel"] = "Mesh" }));
using var session = stage.SessionLayer();
using var edit = stage.Edit(session);
edit.DefinePrim("/Preview", "Panel");
using var preview = edit.Commit();
// Inspect or export the preview layer here.
using var redo = stage.Undo(preview);
```

Python accepts `Stage.open(path, session=True, schemas={"Panel": "Mesh"})`.
In C use `ls_stage_open_with_options`. Supply bases before derived types.
The registry belongs to this stage. Derived types inherit their base's
properties and fallbacks. This does not load plugins or add new properties.

Read `stage.sublayers(root)` and pass the desired strongest-first sequence
to `edit.set_sublayers([Sublayer("anim.usda", offset=12, scale=2)])`.
This replaces the complete list on a direct local layer. Muting with
`stage.set_muted("anim.usda", True)` affects composition only. Pass False
to restore it. Both calls return dependency load reports. Anonymous layers
have no storage identifier and are selected separately from named layers.

Existing calls are unchanged. Rebuild the native library and wrappers together.

## Scene navigation

These operations read a composed stage. OpenUSD names apply to its C++ and
Python APIs. The Layerstack examples use `stage`, `prim`, `attr` and `rel` for a
stage, prim, attribute and relationship.

| OpenUSD | Layerstack Rust | C# | Python | TypeScript |
| --- | --- | --- | --- | --- |
| `GetPseudoRoot` | `view.pseudo_root()` | `stage.GetPseudoRoot()` | `stage.pseudo_root()` | `stage.pseudoRoot()` |
| `GetDefaultPrim` | `view.default_prim()` | `stage.GetDefaultPrim()` | `stage.default_prim()` | `stage.defaultPrim()` |
| `Traverse` then `IsA` | `view.traverse()` and `scene.is_a` | `stage.Traverse("Mesh")` | `stage.traverse(is_a="Mesh")` | `stage.primPaths({isA: "Mesh"})` |
| `GetParent` | `prim.parent()` | `prim.GetParent()` | `prim.parent()` | `prim.parent()` |
| `GetChildren` | `prim.filtered_children(PrimPredicate::DEFAULT)` | `prim.GetChildren()` | `prim.children()` | `prim.childPrims()` |
| `GetAllChildren` | `prim.filtered_children(PrimPredicate::ALL)` | `prim.GetChildren(true)` | `prim.children(include_all=True)` | `prim.childPrims({includeAll: true})` |
| `GetAttribute` | `prim.attribute(name)` | `prim.GetAttribute(name)` | `prim.attribute(name)` | `prim.attribute(name)` |
| `GetTimeSamples` | `attr.sample_times()` | `attr.GetTimeSamples()` | `attr.time_samples()` | `attr.timeSamples()` |
| `GetConnections` | `attr.connections()` | `attr.GetConnections()` | `attr.connections()` | `attr.connections()` |
| `GetRelationship` | `prim.relationship(name)` | `prim.GetRelationship(name)` | `prim.relationship(name)` | `prim.relationship(name)` |
| `GetForwardedTargets` | `rel.forwarded_targets()` | `rel.GetTargets(true)` | `rel.targets(forwarded=True)` | `rel.forwardedTargets()` |

The [C header](../layerstack_ffi/include/layerstack.h) uses absolute paths and
owned lists for navigation. Release sample times with `ls_numeric_free` and
lists with `ls_list_free`. Their contents survive subsequent stage edits.

Default children are active, loaded, defined and non-abstract. Both typed
child queries stop at native instances unless you request instance proxies.
Rust's `all_children()` and TypeScript's `children()` expose the populated
namespace, including proxies. The latter returns strings. Use `childPrims()`
for TypeScript prim objects.

### Native instances

In [this scene](tests/instances.usda), South and North share a prototype.
Loose references the same source without instancing. Default traversal sees
one sphere under Loose. OpenUSD 26.11's `Usd.TraverseInstanceProxies()`
also visits the spheres under South and North.

| Task | C# | Python | TypeScript |
| --- | --- | --- | --- |
| Expand instances | `stage.Traverse("Sphere", instanceProxies: true)` | `stage.traverse(is_a="Sphere", instance_proxies=True)` | `stage.primPaths({isA: "Sphere", instanceProxies: true})` |
| Check a proxy | `prim.GetStatus().InstanceProxy` | `prim.status().instance_proxy` | `prim.instanceProxy` |
| Group instance roots | `stage.GetPrototypes()` | `stage.prototypes()` | `stage.prototypes()` |

The all-prims option also includes inactive, abstract and undefined prims.
It controls a separate filter from instance expansion. C callers can
combine `LS_INCLUDE_ALL` and `LS_INSTANCE_PROXIES` in `ls_stage_traverse`
or `ls_stage_children`. In Rust use `PrimPredicate` with `traverse_with`
or `filtered_children`. Prototype groups follow first-instance traversal
order. Requery after composition changes since group numbers are local
to a snapshot. These groups cover native instances only.

The [navigation scene](tests/navigation.usda) exercises the two child filters,
a connection, a forwarded target and an animated size. On OpenUSD 26.11 the
default children are `Animated` and `Plate`. The full list also contains
`Base`, `Undeclared` and `Off`. The two sample times are −0.5 and 1.5.

## Mesh picking and materials

A renderer picks a triangle, while USD stores polygon faces. Read the buffers
with the **same time and UV set names** used to draw. A UV seam can split a
point into several packed vertices, and material subsets can reorder faces.

| Task | Rust | C# | Python | TypeScript (Stagehand) |
| --- | --- | --- | --- | --- |
| Request extra coordinates | `StageMesh::read_with_uv_sets` | `mesh.Read(uvSets: ["st1"])` | `mesh.read(uv_sets=["st1"])` | `readMesh(stage, path, {uvSets: ["st1"]})` |
| Pack once | `plan.into_buffers(&input)` | Included in `Read` | Included in `read` | `stagehand.buildMesh(input)` |
| Triangle to face | `buffers.triangle_faces[t]` | `data.TriangleFaces[t]` | `data.triangle_faces[t]` | `data.triangleFaces[t]` |
| Vertex to point | `plan.vertex_points()[v]` or returned map | `data.VertexPoints[v]` | `data.vertex_points[v]` | `data.vertexPoints![v]` |
| Material subset | `mesh.subset_paths()[i]` | `range.SubsetPath` | `group.subset_path` | `input.subsets![i].path` |

C callers can read the additional channels with `ls_mesh_channels`,
`ls_mesh_uv_set` and `ls_mesh_range`. Each range spans `count` **indices**
starting at `first`. The final range covers faces in no subset. Look up the
material on the subset prim when present, otherwise on the mesh.

In OpenUSD 26.11, `UsdGeomPrimvar::ComputeFlattened` on the
[plate](tests/geometry.usda) yields four vertex coordinates for `st` and six
face-varying coordinates for `st1`. `UsdGeomSubset::GetGeomSubsets` with
`face` and `materialBind` finds `/Plate/Paint` on face 1. Stagehand packs five
vertices with both sets and draws that face first. These are local-space
triangles of the control mesh. No subdivision surface evaluation is implied.

Existing mesh reads keep their defaults. If constructing a `MeshBuffers`
record directly in C# or Python, supply the four additional fields in order
after the face map (point map, optional colors, extra UV sets and ranges).
Rebuild the native library alongside the wrappers. The C base view is unchanged.

## Primvars before packing

Inspect an authored primvar to keep its interpolation and indices. A mesh
snapshot expands the drawn channels into vertex order. Flattening a primvar
alone expands its indices in USD order, before triangulation or welding.

| OpenUSD C++ and Python | C# | Python | TypeScript |
| --- | --- | --- | --- |
| `UsdGeomPrimvarsAPI::GetPrimvars` | `prim.GetPrimvars()` | `prim.primvars()` | `prim.primvars()` |
| `FindPrimvarWithInheritance` | `prim.GetPrimvar("tint", inherited: true)` | `prim.primvar("tint", inherited=True)` | `prim.primvar("tint", {inherited: true})` |
| `UsdGeomPrimvar::GetIndices` | `pv.GetIndices()` | `pv.indices()` | `pv.indices()` |
| `ComputeFlattened` for numeric values | `pv.ComputeFlattened()` | `pv.flattened()` | `pv.flattened()` |

Rust's `PrimView` and `Primvar` implement these queries. For C use
`ls_stage_primvars`, `ls_stage_find_primvar` and `ls_stage_flatten_primvar`.
Metadata captures the declaring prim at lookup, possibly an ancestor.
Repeat the lookup after edits that may change inheritance. Reads on that
path sample the current stage. Release native numeric snapshots with
`ls_numeric_free`, C# `using` or Python `with`. Native flattening accepts
types supported by the numeric API. TypeScript also handles nonnumeric
values such as token arrays.

The [OpenUSD fixture](../layerstack_conformance/fixtures/primvar_behavior.usda)
gives `packed` an element size of two. Its indices `[2, 0, 1]` rearrange
three pairs. The placeholder at index 1 remains in the result.

```python
pv = stage.prim("/Root/Group/Mesh").primvar("packed")
with pv.attribute.read_numeric() as raw, pv.flattened() as expanded:
    print(raw.copy().tolist())       # [10, 20, 30, 40, 50, 60]
    print(expanded.copy().tolist())  # [50, 60, 10, 20, 30, 40]
```

### Author an indexed palette

The [market example](examples/Canopy/Program.cs) stores two colors for
twelve panels. This smaller version colors two faces of an existing mesh.

```python
from array import array
from layerstack import NumericKind, NumericValue

with stage.edit() as edit:
    plate = edit.prim("/Plate")
    colors = array("f", [0.1, 0.3, 0.9, 0.9, 0.3, 0.1])
    with NumericValue.create("color3f[]", NumericKind.F32, colors) as palette:
        plate.set_primvar("displayColor", palette, "uniform", indices=[0, 1])
    with edit.commit() as receipt:
        print(receipt.target)
```

C# uses `plate.SetPrimvar("displayColor", palette, "uniform", [0, 1])`.
C uses `ls_edit_set_primvar` with an optional `ls_primvar_indices_t`.
TypeScript accepts this operation in a `stage.apply` batch.

```ts
stage.apply([{
  type: "setPrimvar", path: "/Plate", name: "displayColor",
  interpolation: "uniform", indices: [0, 1],
  value: { type: "color3f[]", value: [[0.1, 0.3, 0.9], [0.9, 0.3, 0.1]] },
}], stage.root).release();
```

Each edit writes a default and explicitly sets the element size (one
unless specified). Omitting indices blocks weaker indexing on array
values. Empty indices author an indexed array with zero entries.
For later samples use ordinary value edits on the declared attribute
and its `:indices` attribute. Rust callers with an existing shared index
buffer can use `PrimEdit::create_indexed_primvar_shared`. As in OpenUSD,
authoring an index does not check its range against every sample.
Flattening reports invalid indices.

### Point instancers

A `PointInstancer` stores parallel arrays on one prim. Read its transforms
and prototype targets together, especially if the stage can change during
a frame. The default includes each prototype's local transform and omits
inactive and invisible IDs, just like OpenUSD's
`UsdGeomPointInstancer::ComputeInstanceTransformsAtTime`.

| Task | C# | Python | TypeScript |
| --- | --- | --- | --- |
| Sample visible instances | `stage.GetPointInstances(path)` | `stage.point_instances(path)` | `stage.pointInstances(path)` |
| Include hidden instances | `stage.GetPointInstances(path, applyMask: false)` | `stage.point_instances(path, apply_mask=False)` | `stage.pointInstances(path, {applyMask: false})` |
| Read mask only | `stage.GetInstanceMask(path)` | `stage.instance_mask(path)` | `stage.instanceMask(path)` |

Rust's `PointInstancer::prepare_instance_transforms` provides the sampled
iterator. In C the list of prototype paths and parallel arrays in
`ls_point_instances_view_t` borrow from one owner. Release that owner
with `ls_point_instances_free`. The separate mask uses `ls_bytes_free`.

For the [rocks scene](tests/point_instances.usda), the mask is
`[1, 0, 1]`. An empty mask means every instance is visible. An application
picking the second visible rock needs source array slot 2, even though its
row in the compact result is 1.

```python
rocks = stage.point_instances("/Rocks")
row = 1
source = rocks.indices[row]                         # 2
identity = rocks.ids[row]                           # 9007199254740993
prototype = rocks.prototypes[rocks.prototype_indices[row]]
matrix = rocks.matrices[row * 16:(row + 1) * 16]
print(prototype, list(matrix[12:15]))              # /Rocks/Pebble [4.0, 0.0, 0.0]
```

Keep IDs as signed 64-bit integers (`bigint` in TypeScript). A matrix maps
into the instancer's space. Multiply it on the right by the instancer's
world matrix for world placement using USD row vectors. Specify a separate
base time for motion sampling. Invalid data raises a diagnostic such as
`instancer.prototype_index` without returning a partial result.

## Inspecting materials

The [material audit](examples/audit_materials.py) walks mesh bindings and
inspects each distinct material once. It follows shader inputs through node
graphs and reports authored texture asset paths and broken connections.
The example covers whole-mesh bindings and `UsdUVTexture` file inputs at
default time. Subset bindings need a separate pass over the mesh ranges.

```sh
python3 bindings/examples/audit_materials.py bindings/tests/shading.usda --context preview
```

On [this plate](tests/shading.usda), the preview connection is broken.
The universal output still reaches `/Glaze/Graph/Surface` and its texture
`glaze.png`. The report preserves both the missing preview shader and the
missing metallic input source. Texture names are USD asset values. Reading
them does not fetch files or test whether they exist.

| OpenUSD C++ and Python | C# | Python | TypeScript |
| --- | --- | --- | --- |
| `MaterialBindingAPI.ComputeBoundMaterial` | `prim.BoundMaterial()` | `prim.bound_material()` | `prim.boundMaterial()` |
| `Material.ComputeSurfaceSource` | `material.GetMaterialTerminal()` | `material.material_terminal()` | `material.surface()` |
| `ConnectableAPI.GetInputs(true)` | `prim.InspectShading(authoredOnly: true).Inputs` | `prim.inspect_shading(authored_only=True).inputs` | `shader.inputs({authoredOnly: true})` |
| `Input.GetValueProducingAttributes` | `port.GetValueSources()` | `port.value_sources()` | `port.valueSources()` |

Rust's `Material::compute_terminal_source` tries the requested render contexts
in order, then the universal context unless already requested. An empty
context string identifies universal. A null context means no source was
found. `Port::value_sources` identifies values to sample and shader outputs
a renderer would need to evaluate. Both traces preserve connection order.

The native port tables include schema declarations by default. Each table
and trace captures one revision. Returned prim and attribute handles read
the live stage, so re-inspect after editing connections. For C, release
the snapshots with `ls_shading_free` and `ls_shading_trace_free`. Their
nested lists borrow from those owners.

## Authoring a material

Define prims before using them as sources or targets. One edit can define a
shader, declare its ports, connect a material terminal and bind the material.
The [market example](examples/raise_roof.py) uses this to read each roof's
indexed color palette from one shared surface shader.

```csharp
using var edit = stage.Edit();
var fabric = edit.DefineMaterial("/Fabric");
var shader = edit.DefineShader("/Fabric/Surface", "UsdPreviewSurface");
shader.SetShaderInput("roughness", "float", new Scalar.Real(0.75));
fabric.ConnectToSource("outputs:surface", shader.CreateOutput("surface", "token"));
edit.Prim("/Plate").BindMaterial(fabric.Path);
using var receipt = edit.Commit();
```

| OpenUSD C++ and Python | C# | Python |
| --- | --- | --- |
| `UsdShadeShader.Define` and `CreateIdAttr` | `edit.DefineShader(path, id)` | `edit.define_shader(path, id)` |
| `ConnectableAPI.CreateInput` | `shader.CreateInput(name, type)` | `shader.create_input(name, type_name)` |
| `ConnectableAPI.CreateOutput` | `shader.CreateOutput(name, type)` | `shader.create_output(name, type_name)` |
| `Output.ConnectToSource` | `fabric.ConnectToSource(port, source)` | `fabric.connect_to_source(port, source)` |
| `MaterialBindingAPI.Bind` | `mesh.BindMaterial(path)` | `mesh.bind_material(path)` |
| `MaterialBindingAPI.UnbindDirectBinding` | `mesh.UnbindMaterial()` | `mesh.unbind_material()` |

Input and output creation returns the absolute property path. Connections
take a local destination name including its namespace and an absolute
source property path. Supply the destination type to declare or check it.
Explicitly declare the source when its type differs from the destination.
Disconnect one source by path or omit it to block all connections.

Scalar input writes require a USD type. Numeric values carry their own
type, including roles such as `color3f`. The batch retains them until
commit. A rejected operation reports its zero-based edit index and leaves
the stage unchanged. The shader helper queues two operations, defining
the prim and setting its ID. A receipt undoes the entire transaction.

The native helpers cover direct bindings. TypeScript also supports
collection bindings. Existing generic property edits remain available.

## Editing relationship targets and attribute connections

On the [example rig](tests/property_lists.usda), `/Placed` references
`/Rig`. Both the relationship and the attribute start with paths to A
and B. Edit the lists on `/Placed` in stage coordinates.

```csharp
using var edit = stage.Edit();
var placed = edit.Prim("/Placed");
placed.RemoveTarget("subjects", "/Placed/A");
placed.AddTarget("subjects", "/Placed/C", ListPosition.BackOfAppend);
placed.RemoveConnection("drive", "/Placed/A.out");
placed.AddConnection("drive", "/Placed/C.out");
using var receipt = edit.Commit();
```

```python
from layerstack import ListPosition

with stage.edit() as edit:
    placed = edit.prim("/Placed")
    placed.remove_target("subjects", "/Placed/A")
    placed.add_target("subjects", "/Placed/C", ListPosition.BACK_OF_APPEND)
    placed.remove_connection("drive", "/Placed/A.out")
    placed.add_connection("drive", "/Placed/C.out")
    with edit.commit():
        rig = stage.prim("/Placed")
        assert rig.relationship("subjects").targets() == ["/Placed/B", "/Placed/C"]
        assert rig.attribute("drive").connections() == ["/Placed/C.out", "/Placed/B.out"]
```

An addition goes to the back of the prepend list by default. Choose the
front or back of either the prepend or append list with `ListPosition`.
Removing a path can suppress a weaker layer's entry. To replace the entire
list use `SetTargets` or `SetConnections` (`set_targets` or
`set_connections` in Python). An explicit empty list masks weaker
paths. Use `ClearTargets` or `ClearConnections` (`clear_targets` or
`clear_connections`) to erase the local list opinion and see the weaker
paths again. Connections require a declared attribute and preserve its
value. These operations do not check shader port compatibility.

## Clearing and blocking attribute values

Use the prim in an edit session. These operations preserve metadata,
connections and the attribute declaration. An explicit time is always in
stage coordinates, even through a reference with a layer offset.

| C# | Python | TypeScript edit | Effect in the selected layer |
| --- | --- | --- | --- |
| `ClearValue("size")` | `clear_value("size")` | `clearValue` | Erase the default only |
| `ClearValue("size", 12)` | `clear_value("size", time=12)` | `clearValue` with `time` | Erase one time sample |
| `ClearAttribute("size")` | `clear_attribute("size")` | `clearAttribute` | Erase the default, samples and spline to reveal weaker opinions |
| `BlockValue("size")` | `block_value("size")` | `blockValue` | Replace those opinions with a value block. Schema fallback may still apply |
| `BlockAnimation("size")` | `block_animation("size")` | `blockAnimation` | Suppress animation and allow a weaker default to resolve |

To keep the static default from the original shot, author the animation
block in a stronger layer. A block in the shot's own layer would replace
that default too. See the [fixed lens preview](examples/preview_lens.py).

## Editing typed metadata

The [camera example](examples/CameraMove/Program.cs) writes a move name
and a take number into `/Shot`'s `customData`. To advance the take, author
only the nested key. A full replacement of the target's dictionary would
discard other entries it owns. Copying the composed dictionary into the
target would also freeze values that should keep coming from weaker layers.

```csharp
using var edit = stage.Edit();
var shot = edit.Prim("/Shot");
shot.SetMetadata("customData", new AttributeValue("int", new Scalar.Signed(2)), "production:take");
using var receipt = edit.Commit();
var take = stage.GetPrim("/Shot").GetMetadata("customData", "production:take");
```

```python
from layerstack import AttributeValue, Scalar, ScalarKind

with stage.edit() as edit:
    shot = edit.prim("/Shot")
    shot.set_metadata("customData", AttributeValue("int", Scalar(ScalarKind.SIGNED, 2)),
                      "production:take")
    with edit.commit():
        production = stage.prim("/Shot").metadata("customData", "production")
        assert production["take"].value.value == 2
```

Use `ClearMetadata("customData", "production:take")` or
`clear_metadata("customData", "production:take")` to remove only the
target's opinion and reveal any weaker take. Omit the key path to read,
replace or clear a whole field. A dictionary is a `DictionaryValue` in C#
and a `dict` in Python. Leaves use `AttributeValue` to distinguish USD
types with the same host representation, such as `string` and `token`.
The returned data is detached from the stage. Missing keys return
`null` or `None`.

Attributes and relationships have the same read methods. To author
property metadata, add a `MetadataEdit` with a property path to the same
session. For example, `edit.Add(new MetadataEdit("/Shot/Camera.focalLength",
"hidden", new AttributeValue("bool", new Scalar.Boolean(true))))`
authors a field on a schema-defined attribute. A null edit value clears
the field or key.

The native adapters support the scalar types in the
[C header](../layerstack_ffi/include/layerstack.h) and up to 32 nested
dictionaries. A whole-field read reports `value.unsupported` if an entry
is outside that set, such as an array. Reading or editing a supported key
still works and leaves unsupported siblings intact. TypeScript already
exposes dictionaries as maps and supports whole-field edits through
`setMetadata` and `clearMetadata`.

## Which layer supplied this value?

A spec stack lists authored sites, strongest first. An explanation shows
the opinions consulted for one value at one time. A connection-only spec
can appear in the stack without participating in value resolution.

| OpenUSD | C# | Python |
| --- | --- | --- |
| `UsdPrim.GetPrimStackWithLayerOffsets` | `prim.GetPrimStack()` | `prim.prim_stack()` |
| `UsdProperty.GetPropertyStackWithLayerOffsets` | `property.GetPropertyStack()` | `prop.property_stack()` |
| `UsdAttribute.GetResolveInfo` and `GetBracketingTimeSamples` | `attribute.Explain(14)` | `attr.explain(time=14)` |

The native stacks use Rust's `Prim::sources` and `Property::opinions`.
They keep repeated visits through different arcs. Property stacks describe
static composition. Query an attribute at a particular time with `explain`
to see its resolution method, including value clips. Each result owns the
source information. It omits the value payload, which can be a large mesh
array. TypeScript's `attr.explain(14)` also returns the value and an edit
target for each mappable opinion.

In [the delayed cube](tests/opinions.usda), the reference maps layer time
to stage time by multiplying by two and adding ten. The samples at 1 and 3
therefore bracket stage time 14 at 12 and 16. The
[animation reviewer](examples/review_animation.py) lists the contributing
spec paths and time mappings for each animated attribute.

```python
with Stage.open("target/market/market.usda") as stage:
    points = stage.prim("/Market/East/Roof").attribute("points")
    for opinion in points.explain().opinions:
        print(opinion.identifier, opinion.spec_path, opinion.role, opinion.detail)
```

The local points in `market.usda` contribute the value. The referenced
`/Canopy.points` in `canopy.usdc` is shadowed. The west roof still uses
the shared points. A schema-only attribute has an empty property stack
and may still resolve a fallback value.

## Playback and spline curves

`stage.timing()` and `stage.GetTiming()` distinguish authored playback
ranges from defaults. The time-code rate controls the stage timeline and
the frame rate controls presentation. Set both explicitly in a root edit.
[AnimateFin](examples/AnimateFin/Program.cs) sets a one-second range.
[The Python bake](examples/bake_fin.py) turns that rig into a standalone
mesh with 25 point samples, then checks every reopened frame.

For ordinary playback, read attributes at stage time. For a curve editor,
`attr.spline()` in Python or `attr.ReadSpline()` in C# takes a detached
snapshot of the winning spline. A stronger default can hide it. Knots,
values and derivatives are in stage coordinates. At a jump, use
`curve.evaluate(t, before=True)` for the left limit and
`curve.evaluate(t, derivative=True)` for the right derivative. Blocked
segments have no value. The snapshot is read-only. Use time samples for
new animation. Rebuild the library and adapters together.

### Preparing value clips

Timed attribute reads use resident layers. When a scene uses value clips,
prepare each attribute at its requested stage time **before** relying on a
read. Otherwise a weaker default may appear in place of a clip sample.
C, C# and Python expose `ls_stage_prepare_clip_query`,
`attr.PrepareClipQuery(time)` and `attr.prepare_clip_query(time)`.
The query loads only demanded sources within the caller's budgets.
A default-time query prepares untimed inspection.

```python
attr = stage.attribute("/Model.height")
plan = attr.prepare_clip_query(12, max_loads=4, max_demands=64)
if plan.complete:
    print(attr.read_scalar(time=12))
elif plan.unavailable:
    for source in plan.unavailable:
        print("Supply", source.identifier)
else:
    print(plan.error, plan.failures, plan.issues, plan.budget_exhausted)
```

For host-backed stages, call `stage.supply_asset(identifier, data)` with
each answer and repeat preparation. Inspect all failures and issues before
retrying. Zero loads previews the plan. A completed query can describe a
gap, in which case a scalar read reports `value.not_found`. Each report
is a snapshot. Release C reports with `ls_clips_free`.

## Playing and editing a rig

[AnimateFin](examples/AnimateFin/Program.cs) authors a triangle, a moving
joint and a sparse blend shape from C#. It writes USDC and replays three
poses through the same caller-owned vector buffer. Run it with
`python3 bindings/run.py examples` alongside the other examples.

```python
with Stage.open("fin.usdc") as stage:
    fin = stage.prim("/Fish/Fin")
    binding = fin.skinning()
    print(stage.prim(binding.skeleton).joints())
    print(fin.blend_shapes())
    with fin.deformed_points(13) as points:
        print(tuple(points.copy()[-3:]))  # (1.0, 1.0, 1.0)
```

For CPU playback use `DeformedPoints` and `DeformedNormals` on bound
geometry. These arrays follow source geometry order in skeleton space.
Draw buffers may split vertices at seams. Use their point mapping before
updating positions. An unbound prim reports `skel.unbound`.

For a GPU skinning pass start with `BlendShapedPoints` in geometry space,
including sparse offsets and inbetweens. Multiply row vectors by
`GeomBindTransform` first. `JointIndices` index `SkinningTransforms` in
the binding's order, which can differ from the skeleton's joint order.
Use `GetSkinning()` for the method, block size and constant or vertex
interpolation. Weights are unnormalized. For a skeleton's hierarchy,
pair `GetJoints()` with `LocalTransforms` or `SkeletonTransforms`.
For blend shapes without a skeleton use the geometry-space calls.

Each numeric snapshot owns its data and can outlive the stage. Dispose it
when done. Evaluators are created on first use and track stage edits and
undo. Each call observes one revision. Serialize editing with a sequence
of reads when all inputs must describe the same pose.

## Composing a shot

Open with `load_payloads=False` (C# `new StageOptions(LoadPayloads: false)`)
to inspect a hierarchy before requesting heavy geometry.

```python
with stage.edit() as edit:
    tree = edit.define_xform("/Tree")
    tree.add_payload("oak.usda", "/Oak", offset=12, scale=2)
    tree.add_variant("season", "winter")
    tree.set_variant_selection("season", "winter")
    edit.commit().close()
report = stage.set_payload_loaded("/Tree", True)
```

Load rules change stage state only. A host-backed stage still needs answers
for pending assets. Edit the selected branch through a variant edit target.
Pass an empty asset for an internal reference. To remove a single arc,
match the authored asset, prim path, offset and scale. Clearing the local
list reveals weaker opinions. `set_active(None)` and
`set_instanceable(None)` likewise clear local flags. To declare a
relationship without replacing weaker targets, use `create_relationship`.

C# callers can keep existing source calls and recompile against the extended
`AddReference` and `AddPayload` signatures. The original C functions remain available.

## Following references and variants

`Prim.GetCompositionArcs()` in C# and `prim.composition_arcs()` in Python
read the same graph as TypeScript's `prim.compositionArcs()` and Rust's
`Prim::composition_graph`. Compare with OpenUSD's
`UsdPrimCompositionQuery.GetCompositionArcs`. Each parent index belongs to
one snapshot. Layer occurrences include the time offset and scale at that
site, even when several arcs read the same layer.

In the market, the east roof's reference has three distinct pieces of
information. Its authored asset path is `./canopy.usdc`. Its authoring layer
is `market.usda`. Its layer stack starts at the resolved canopy asset. An
internal reference can have an authoring layer without an asset path.

Read the available choices before changing a selection. In the
[composition example](tests/composition.usda), the same live shape handle
reads a cube, a sphere and then a cube again.

```python
with Stage.open("bindings/tests/composition.usda") as stage:
    placed = stage.prim("/Placed")
    shape = stage.prim("/Placed/Shape")
    style = placed.variant_sets()["style"]
    assert "round" in style.choices and shape.is_a("Cube")
    with stage.edit() as edit:
        edit.prim(placed.path).set_variant_selection("style", "round")
        with edit.commit() as changed:
            assert shape.is_a("Sphere")
            stage.undo(changed).close()
    assert shape.is_a("Cube")
```

C# uses `placed.GetVariantSets()["style"]` and
`edit.Prim(placed.Path).SetVariantSelection("style", "round")`.
TypeScript uses `prim.variantSets()`. In C, release the two snapshots
with `ls_arcs_free` and `ls_variants_free`. Their strings and choice
lists remain valid until release.

## Editing through a reference or variant

Use `stage.edit()` for a local override. To change the source shared by
several placements, select an occurrence from the composition graph and
edit through it. The [palette preview](examples/recolor_canopy.py) edits
one roof and checks both placements before undoing.

```python
with Stage.open("bindings/tests/opinions.usda") as stage:
    delayed = stage.prim("/Delayed")
    arc = next(a for a in delayed.composition_arcs() if a.kind == "references")
    with delayed.arc_edit_target(arc) as target, target.layer() as layer:
        assert target.map_to_spec_path("/Delayed.size") == "/Source.size"
        with target.edit() as edit:
            edit.prim(delayed.path).set("size", Scalar(ScalarKind.REAL, 12), time=14)
            with edit.commit() as receipt:
                source = stage.prim("/Source").attribute("size")
                assert source.read_scalar(time=2).value.value == 12
                data = stage.export_layer(layer)
                stage.undo(receipt).close()
```

Here the offset is 10 and the scale is 2. The edit uses stage time 14,
which lands at layer time 2. Select a different layer in the same arc
with `layer_index` (zero is strongest). A path outside a reference maps
to `None` and writing it rejects the entire batch. Stage metadata requires
a direct root layer edit. The stage checks the mapping again on commit,
so reselect the arc if a variant switch removed it.

C# uses `prim.GetArcEditTarget(arc)`, `target.MapToSpecPath(path)`,
`target.Edit()` and `target.GetLayer()`. Keep the stage and target open
through commit. Dispose the layer separately. In C, pass the arc kind,
site and layer occurrence to `ls_stage_arc_edit_target`, commit with
`ls_stage_apply_target` and release with `ls_edit_target_free`.
These correspond to Rust's `Prim::edit_target_for_occurrence`,
TypeScript's `arc.editTarget()` and OpenUSD's `UsdEditTarget(layer, node)`.

For a direct local variant, even an unselected one, use
`stage.variant_edit_target("/Asset{style=plain}")` or
`stage.GetVariantEditTarget("/Asset{style=plain}")`. This uses layer
time, like `UsdEditTarget::ForLocalDirectVariant`. Paths outside the
variant's prim still map to themselves. To account for sublayer time
offsets, use the selected variant's composition arc.

## Refreshing cached objects after an edit

An edit, undo or redo returns a receipt. Query its captured changes even
after the stage closes. The first native query indexes the change rows
by path. Subsequent queries search that index and walk the path's
ancestors. The [palette preview](examples/recolor_canopy.py) checks that
both palettes changed and the point buffers stayed valid.

```python
if receipt.impact("/Market").subtree_affected:
    for roof in cached_roofs:
        points = receipt.impact(roof.path + ".points")
        if points.resynced:
            roof.rebuild_geometry()
        elif points.info_only:
            roof.refresh_points(points.fields)
```

Here `cached_roofs` and its refresh methods belong to the application.
A resync can remove the object altogether. An info-only change applies
to the exact path and can have no named fields. Property metadata fields
use `metadata:key`. On a prim, `affected` includes its own properties,
while `subtree_affected` also includes descendants. Track dependencies
such as a parent's transform or a bound material separately.

| API | Query |
| --- | --- |
| OpenUSD | `UsdNotice::ObjectsChanged` with `ResyncedObject`, `ChangedInfoOnly` and `GetChangedFields` |
| Rust | `Changes::affects_prim`, `affects_subtree`, `fields_of_property` |
| C | `ls_receipt_impact`, then `ls_receipt_change` for the field range |
| Python | `receipt.impact(path)` |
| C# | `receipt.Impact(path)` |
| TypeScript | `new ChangeIndex(receipt.changes).impact(path)` or index one `onChange` notice |

Keep the native receipt open while querying it. Returned managed
results can outlive the receipt. In TypeScript, build one index per
notice and reuse it across paths.

## Checking a scene

[repair_triangle.py](examples/repair_triangle.py) places a supplier's
mesh under a new path. It follows an invalid index back to its authored
spec, previews a local correction, validates again and undoes the edit.
Run it with `python3 bindings/run.py examples`.

```python
report = stage.validate(validators=["MeshTopology"], prim="/World",
                        subtree=True, times=[None, 12, 24])
for failure in report.failures:
    print("Incomplete", failure.rule, failure.message)
for problem in report.problems:
    print(problem.severity, problem.site.path, problem.message)
print("Mesh evaluations", report.work.mesh_time_evaluations)
```

C# accepts `stage.Validate(["MeshTopology"], prim: "/World", subtree: true,
times: [null, 12, 24])`. Use `stage.GetValidators()` or `stage.validators()`
to discover rule IDs and descriptions. A short name or full identifier
selects a rule. Keywords add matching rules. With neither filter a run
selects every rule. Only stage runs gather package evidence. An unanswered
host request can leave a check incomplete. Confirming a missing reference
absent lets the validator report a scene problem instead.

The native APIs use the stock OpenUSD shader registry. They report
applicable fixer names and descriptions. Validation itself never edits
the stage. The TypeScript package also supports a custom shader registry
and the `fixValidationProblem` edit.

In C, zero-initialize `ls_validation_options_t` for a whole-stage run at
default time. On success inspect `ls_validation_view` for validity,
problem and failure counts, and work performed. All sites and lists in
the report remain valid until `ls_validation_free`. The separate list
from `ls_stage_validators` belongs to the caller.
