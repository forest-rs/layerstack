// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

using System.Numerics;
using Layerstack;

static void Check(bool condition, string message)
{
    if (!condition)
        throw new InvalidOperationException(message);
}

using (var doc = Stage.Create("stage.usda", new StageOptions(Session: true,
    Schemas: new Dictionary<string, string> { ["Panel"] = "Mesh" })))
using (var session = doc.SessionLayer())
using (var rootLayer = doc.RootLayer())
{
    using var edit = doc.Edit(session);
    edit.DefinePrim("/Preview", "Panel");
    using var preview = edit.Commit();
    Check(doc.Prims().Single().Path == "/Preview", "session preview");
    using var undone = doc.Undo(preview);
    using var layers = doc.Edit();
    var sub = new Sublayer("model.usda", 10, 2);
    layers.SetSublayers(sub);
    using var inserted = layers.Commit();
    Check(doc.Sublayers(rootLayer).Single() == sub, "sublayer offset");
    doc.SetMuted(sub.Asset, true);
    Check(doc.MutedLayers().Single() == sub.Asset, "mute pending layer");
    doc.SetMuted(sub.Asset, false);
}

using (var set = Stage.Create("set.usda", new StageOptions(LoadPayloads: false)))
{
    set.SupplyAsset("tree.usda", "#usda 1.0\ndef Xform \"Tree\" {\n def Mesh \"Leaves\" {}\n}"u8.ToArray());
    using var edit = set.Edit();
    var tree = edit.DefineXform("/Tree");
    tree.AddPayload("tree.usda", "/Tree", offset: 10);
    tree.AddVariant("season", "winter");
    tree.SetVariantSelection("season", "winter");
    tree.CreateRelationship("owner");
    using var changes = edit.Commit();
    Check(!set.Prims().Any(p => p.Path == "/Tree/Leaves"), "deferred payload");
    set.SetPayloadLoaded("/Tree", true);
    Check(set.Prims().Any(p => p.Path == "/Tree/Leaves"), "loaded payload");
}

using (var curve = Stage.OpenBytes("curve.usda",
    "#usda 1.0\ndef \"Clip\" {\n double fade.spline = { 1: 1; post linear, 5: 9; post held }\n}"u8))
using (var spline = curve.GetAttribute("/Clip.fade")!.ReadSpline())
{
    Check(spline.GetKnots()[0].Interpolation == KnotInterpolation.Linear, "linear knot");
    Check(spline.Evaluate(3) == 5 && spline.Evaluate(3, derivative: true) == 2, "spline value and slope");
}

using (var clips = Stage.OpenBytes("models/root.usda", """
#usda 1.0
def "Model" (
    clips = {
        dictionary default = {
            asset[] assetPaths = [@./clip.usda@]
            string primPath = "/Clip"
            double2[] active = [(0, 0)]
        }
    }
) {
    double height
}
"""u8))
{
    var height = clips.GetAttribute("/Model.height")!;
    Check(height.PrepareClipQuery(2, maxLoads: 0).BudgetExhausted, "budgeted clip planning");
    var pending = height.PrepareClipQuery(2).Unavailable.Single();
    Check(pending.Identifier == "models/clip.usda", "clip supply key");
    clips.SupplyAsset(pending.Identifier!, "#usda 1.0\ndef \"Clip\" {\n double height.timeSamples = {1: 10, 3: 20}\n}"u8.ToArray());
    Check(height.PrepareClipQuery(2).Complete && height.ReadScalar(2).Value is Scalar.Real(15),
        "interpolated clip");
}

// An authoring tool can keep its vector storage across frames.
{
    var landmarks = Enumerable.Range(0, 32768).Select(i => new Vector3(i, i % 128, i / 128)).ToArray();
    using var value = NumericValue.Create("point3f[]", landmarks);
    Check(value.Layout.ElementCount == 32768 && value.Layout.Components == 3, "dense vector shape");
    var buffer = new Vector3[landmarks.Length + 1];
    buffer[^1] = -Vector3.One;
    Check(value.CopyTo(buffer.AsSpan()) == landmarks.Length && buffer[^1] == -Vector3.One, "copy length and tail");
    Check(buffer.AsSpan(0, landmarks.Length).SequenceEqual(landmarks), "packed Vector3 data");
    using var slice = NumericValue.Create<Vector3>("normal3f[]", landmarks.AsSpan(10, 2));
    Check(slice.Copy<float>().Length == 6 && slice.Copy<Vector3>()[0] == landmarks[10], "vector slice");
    using var empty = NumericValue.Create("point3f[]", Array.Empty<Vector3>());
    Check(empty.CopyTo(Span<Vector3>.Empty) == 0, "empty vectors");
    try
    {
        value.CopyTo(buffer.AsSpan(0, 1));
        throw new InvalidOperationException("short vector destination accepted");
    }
    catch (ArgumentException) { }
    using var scalars = NumericValue.Create("float[]", new float[] { 1, 2, 3 });
    try
    {
        scalars.Copy<Vector3>();
        throw new InvalidOperationException("scalar array reinterpreted as vectors");
    }
    catch (ArgumentException) { }
    try
    {
        using var invalid = NumericValue.Create("float[]", new[] { Vector3.One });
        throw new InvalidOperationException("vector input accepted for scalar array");
    }
    catch (ArgumentException) { }
}

using (var stage = Stage.Open(Path.Combine(Path.GetDirectoryName(args[0])!, "bad_mesh.usda")))
{
    Check(stage.GetValidators().ContainsKey("layerstack:MeshTopology"), "validator catalog");
    var report = stage.Validate(["MeshTopology"], prim: "/Plate", times: [2, 1, 2]);
    Check(!report.Valid && report.Failures.Length == 0 && report.Work.MeshTimeEvaluations == 2, "validation work");
    Check(report.Problems.Select(p => p.Time).SequenceEqual([1.0, 2.0]), "ordered findings");
    Check(report.Problems[0].Site is { Path: "/Plate.faceVertexIndices", Spec: "/Plate.faceVertexIndices", Layer.Identifier: not null }, "authored source");
}

using (var stage = Stage.Create("shot.usda"))
{
    using var edit = stage.Edit();
    var lens = edit.DefineCamera("/Cam");
    lens.Projection.Set("perspective");
    lens.ClippingRange.Set(0.125f, 1000f);
    lens.FocalLength.Set(35, time: 1);
    lens.FocalLength.Set(55, time: 25);
    var fill = edit.DefineDomeLight("/Fill");
    fill.Color.Set(Vector3.One);
    fill.TextureFile.Set("sky.exr");
    using var receipt = edit.Commit();
    Check(stage.ReadScalar("/Cam.focalLength", 13).Value is Scalar.Real(45), "camera sample");
    Check(stage.ReadScalar("/Fill.inputs:texture:file").Value is Scalar.Asset("sky.exr"), "typed asset");
    using var clipping = stage.ReadNumeric("/Cam.clippingRange");
    Check(clipping.Copy<float>().SequenceEqual([0.125f, 1000f]), "typed range");
    using var second = stage.Edit();
    second.Camera("/Cam").FocalLength.Set(85, time: 13);
    using var updated = second.Commit();
    Check(stage.ReadScalar("/Cam.focalLength", 13).Value is Scalar.Real(85), "existing camera");
    using var undo = stage.Undo(updated);
    Check(stage.ReadScalar("/Cam.focalLength", 13).Value is Scalar.Real(45), "camera undo");
    try
    {
        lens.FocalLength.Set(50);
        throw new InvalidOperationException("stale lens editor");
    }
    catch (ObjectDisposedException) { }
}

using (var stage = Stage.Create("metadata.usda"))
{
    using var edit = stage.Edit();
    var camera = edit.DefinePrim("/Lens", "Camera");
    var label = new AttributeValue("string", new Scalar.String("Close-up"));
    var revision = new AttributeValue("int", new Scalar.Signed(7));
    camera.SetMetadata("customData", new DictionaryValue(new Dictionary<string, MetadataValue>
    {
        ["label"] = label, ["revision"] = revision,
    }), "rig");
    edit.Add(new MetadataEdit("/Lens.focalLength", "customData", label, "ui:label"));
    using var receipt = edit.Commit();
    var lens = stage.GetPrim(camera.Path);
    var snapshot = (DictionaryValue)lens.GetMetadata("customData", "rig")!;
    Check(snapshot.Entries["revision"] == revision, "typed dictionary");
    Check(lens.GetAttribute("focalLength")!.GetMetadata("customData", "ui:label") == label, "property metadata");
    using var clear = stage.Edit();
    clear.Prim(camera.Path).ClearMetadata("customData", "rig:revision");
    using var cleared = clear.Commit();
    Check(lens.GetMetadata("customData", "rig:revision") == null &&
        lens.GetMetadata("customData", "rig:label") == label, "clear one key");
    Check(snapshot.Entries["revision"] == revision, "detached metadata");
    using var restored = stage.Undo(cleared);
    Check(lens.GetMetadata("customData", "rig:revision") == revision, "undo metadata");
}

using (var stage = Stage.Create("clay.usda"))
{
    using var edit = stage.Edit();
    var plate = edit.DefineMesh("/Plate");
    var clay = edit.DefineMaterial("/Clay");
    var shader = edit.DefineShader("/Clay/Surface", "UsdPreviewSurface");
    shader.SetShaderInput("roughness", "float", new Scalar.Real(0.25));
    using (var red = NumericValue.Create("color3f", new float[] { 1, 0, 0 }))
        shader.SetShaderInput("diffuseColor", red);
    clay.ConnectToSource("outputs:surface", shader.CreateOutput("surface", "token"), "token");
    plate.BindMaterial(clay.Path, "preview", "strongerThanDescendants");
    using var receipt = edit.Commit();
    var platePrim = stage.GetPrim(plate.Path);
    var material = platePrim.BoundMaterial("preview")!;
    var inputs = material.GetMaterialTerminal().Shader!.InspectShading().Inputs;
    Check(inputs["roughness"].Attribute.ReadScalar().Value is Scalar.Real(0.25), "authored roughness");
    Check(inputs["diffuseColor"].TypeName == "color3f", "authored color");
    using var remove = stage.Edit();
    remove.Prim(plate.Path).UnbindMaterial("preview");
    remove.Prim(clay.Path).DisconnectSource("outputs:surface");
    using var removed = remove.Commit();
    Check(platePrim.BoundMaterial("preview") == null && material.GetMaterialTerminal().Shader == null, "disconnect");
    using var restored = stage.Undo(removed);
    Check(platePrim.BoundMaterial("preview")?.GetMaterialTerminal().Shader?.Path == shader.Path, "restore material");
    using var undo = stage.Undo(receipt);
    Check(stage.Traverse().Length == 0, "undo material");
}

using (var stage = Stage.Open(Path.Combine(Path.GetDirectoryName(args[0])!, "composition.usda")))
{
    var placed = stage.GetPrim("/Placed");
    var sets = placed.GetVariantSets();
    Check(sets["style"].Choices.SequenceEqual(["plain", "round"]) && sets["finish"].Selection == null, "variants");
    var arcs = placed.GetCompositionArcs();
    using var target = placed.GetArcEditTarget(arcs[2]);
    using var direct = stage.GetVariantEditTarget("/Asset{style=plain}");
    Check(direct.MapToSpecPath("/Asset/Shape.size") == "/Asset{style=plain}Shape.size", "direct variant target");
    Check(arcs[0].Parent == null && arcs[1].AuthoringLayer == arcs[0].Stack, "reference author");
    Check(arcs[2] is { Kind: "variants", Parent: 1 } && arcs[2].Layers.Single() is { Offset: 10, Scale: 2 },
        "variant inside retimed reference");
    using var edit = stage.Edit();
    edit.Prim(placed.Path).SetVariantSelection("style", "round");
    using var changed = edit.Commit();
    Check(sets["style"].Selection == "plain" && placed.GetVariantSets()["style"].Selection == "round",
        "selection snapshot");
    try
    {
        target.MapToSpecPath("/Placed/Shape");
        throw new InvalidOperationException("stale target was accepted");
    }
    catch (LayerstackException error) when (error.Code == "edit.stale_edit_target") { }
    using var restored = stage.Undo(changed);
    Check(placed.GetVariantSets()["style"].Selection == "plain", "undo variant selection");
}

using (var stage = Stage.Open(Path.Combine(Path.GetDirectoryName(args[0])!, "property_lists.usda")))
{
    var prim = stage.GetPrim("/Placed");
    var subjects = prim.GetRelationship("subjects")!;
    var drive = prim.GetAttribute("drive")!;
    using var edit = stage.Edit();
    var placed = edit.Prim(prim.Path);
    placed.AddTarget("subjects", "/Placed/C", ListPosition.BackOfAppend);
    placed.RemoveTarget("subjects", "/Placed/A");
    placed.AddConnection("drive", "/Placed/C.out");
    placed.RemoveConnection("drive", "/Placed/B.out");
    using var changed = edit.Commit();
    Check(subjects.GetTargets().SequenceEqual(["/Placed/B", "/Placed/C"]), "append a target");
    Check(drive.GetConnections().SequenceEqual(["/Placed/C.out", "/Placed/A.out"]), "prepend a source");
    using var mask = stage.Edit();
    mask.Prim(prim.Path).SetConnections("drive");
    using var masked = mask.Commit();
    Check(drive.GetConnections().Length == 0, "explicit empty list");
    using var clear = stage.Edit();
    clear.Prim(prim.Path).ClearTargets("subjects");
    clear.Prim(prim.Path).ClearConnections("drive");
    using var restored = clear.Commit();
    Check(subjects.GetTargets().SequenceEqual(["/Placed/A", "/Placed/B"]), "restore weaker targets");
    Check(drive.GetConnections().SequenceEqual(["/Placed/A.out", "/Placed/B.out"]), "restore weaker connections");
}

ValueExplanation delayed;
using (var stage = Stage.Open(Path.Combine(Path.GetDirectoryName(args[0])!, "opinions.usda")))
{
    var prim = stage.GetPrim("/Delayed");
    Check(prim.GetPrimStack().Select(row => row.SpecPath).SequenceEqual(["/Delayed", "/Source"]), "prim stack");
    Check(prim.GetRelationship("owner")!.GetPropertyStack()[1].SpecPath == "/Source.owner", "relationship stack");
    delayed = prim.GetAttribute("size")!.Explain(14);
    using var target = prim.GetArcEditTarget(prim.GetCompositionArcs()[1]);
    using var layer = target.GetLayer();
    Check(target.MapToSpecPath("/Delayed.size") == "/Source.size" && target.MapToSpecPath("/Blocked") == null,
        "mapped source path");
    using var edit = target.Edit();
    edit.Prim(prim.Path).Set("size", new Scalar.Real(12), 14);
    using var receipt = edit.Commit();
    var size = stage.GetPrim("/Source").GetAttribute("size")!;
    Check(size.ReadScalar(2).Value is Scalar.Real(12) && size.GetTimeSamples().Length == 3, "mapped sample");
    using var undo = stage.Undo(receipt);
    Check(size.GetTimeSamples().Length == 2, "undo mapped sample");
    using var erase = target.Edit();
    erase.Prim(prim.Path).ClearValue("size", 12);
    using var erased = erase.Commit();
    Check(size.GetTimeSamples().SequenceEqual([3d]), "remove mapped sample");
    using var restoredSample = stage.Undo(erased);
    Check(size.GetTimeSamples().SequenceEqual([1d, 3d]), "restore mapped sample");
    using var clear = stage.Edit();
    clear.Prim("/Blocked").ClearAttribute("size");
    using var cleared = clear.Commit();
    Check(stage.GetPrim("/Blocked").GetAttribute("size")!.ReadScalar(2).Value is Scalar.Real(4),
        "clear reveals weaker animation");
    using var stop = stage.Edit();
    stop.Prim("/Blocked").BlockAnimation("size");
    using var stopped = stop.Commit();
    Check(stage.GetPrim("/Blocked").GetAttribute("size")!.GetTimeSamples().Length == 0,
        "block weaker animation");
    using var block = stage.Edit();
    block.Prim("/Blocked").BlockValue("size");
    using var valueBlock = block.Commit();
    var blocked = stage.GetPrim("/Blocked").GetAttribute("size")!.Explain(2);
    Check(blocked.Source.Kind == ValueSourceKind.Fallback && blocked.Opinions[1].Detail == "cutOffByBlock",
        "blocked value");
}
Check(delayed.Samples == (12d, 16d), "stage-time sample bracket");
Check(delayed.Opinions.Single() is { Arc: "references", SpecPath: "/Source.size", Offset: 10, Scale: 2 },
    "reference offset");

Shading surface;
using (var stage = Stage.Open(Path.Combine(Path.GetDirectoryName(args[0])!, "shading.usda")))
{
    var material = stage.GetPrim("/Plate").BoundMaterial()!;
    var trace = material.GetMaterialTerminal(contexts: ["preview"]);
    Check(trace.Context == "" && trace.Issues.Single().At == "/Glaze/Missing.outputs:surface", "preview fallback");
    Check(trace.Sources.Single().Chain[1] == "/Glaze/Graph.outputs:out", "node graph");
    surface = trace.Shader!.InspectShading();
    var roughness = surface.Inputs["roughness"];
    Check(roughness.SdrMetadata["page"] == "basic" && roughness.Attribute.ReadScalar().Value is Scalar.Real(0.75),
        "port metadata and scalar");
    Check(roughness.GetValueSources().Sources.Single().Kind == "authoredValue", "authored input");
    Check(surface.Inputs["diffuseColor"].GetValueSources().Sources.Single().Attribute.Prim.Name == "Texture",
        "upstream shader");
    Check(stage.GetPrim("/Light").InspectShading(authoredOnly: true).Inputs.Single().Key == "intensity", "authored ports");
    Check(stage.GetPrim("/Clear").InspectShading().BaseMaterial?.Path == "/Glaze", "base material");
    Check(stage.GetPrim("/Empty").GetMaterialTerminal().Context == null, "absent context");
}
Check(surface.ShaderId == "UsdPreviewSurface" && surface.SdrMetadata["role"] == "surface", "shader metadata");
Check(surface.Inputs["metallic"].InvalidConnections.Single() == "/Glaze/Graph/Missing.outputs:r", "broken input");

PointInstances visible;
using (var stage = Stage.Open(Path.Combine(Path.GetDirectoryName(args[0])!, "point_instances.usda")))
{
    visible = stage.GetPointInstances("/Rocks");
    Check(stage.GetInstanceMask("/Rocks").SequenceEqual(new byte[] { 1, 0, 1 }), "point instance mask");
    var all = stage.GetPointInstances("/Rocks", applyMask: false);
    Check(all.PrototypeIndices.SequenceEqual([0u, 1u, 0u]) && all.Matrices[29] == 5, "prototype transform");
    var local = stage.GetPointInstances("/Rocks", includePrototypeTransform: false, applyMask: false);
    Check(local.Matrices[29] == 0, "exclude prototype transform");
}
Check(visible.Count == 2 && visible.Indices.SequenceEqual([0u, 2u]) && visible.Matrices[28] == 4,
    "point instance source positions");
Check(visible.Ids[1] == 9007199254740993L && visible.Prototypes[1] == "/Rocks/Boulder", "instance identity");

Prototype[] groups;
using (var stage = Stage.Open(Path.Combine(Path.GetDirectoryName(args[0])!, "instances.usda")))
{
    groups = stage.GetPrototypes();
    var north = stage.GetPrim("/North");
    Check(north.GetStatus().Instance && north.GetChildren().Length == 0, "default stops at instances");
    Check(north.GetChildren(instanceProxies: true).Single().GetStatus().InstanceProxy, "proxy child");
    Check(stage.Traverse("Sphere").Single().Path == "/Loose/Bulb", "plain reference");
    Check(stage.Traverse("Sphere", instanceProxies: true).Select(p => p.Path)
        .SequenceEqual(["/South/Bulb", "/North/Bulb", "/Loose/Bulb"]), "expanded traversal");
}
Check(groups.Length == 2 && groups[0].Instances.SequenceEqual(["/South", "/North"])
    && groups[1].Instances.Single() == "/Desk", "prototype groups survive stage disposal");

using (var stage = Stage.Create("plate.usda"))
{
    using var edit = stage.Edit();
    var plate = edit.DefineMesh("/Plate");
    int[] indices = [1, 0];
    using (var data = NumericValue.Create("float[]", new float[] { 1, 2, 3, 4 }))
    {
        plate.SetPrimvar("weight", data, "vertex", indices, elementSize: 2);
        plate.SetPrimvar("empty", data, "vertex", []);
    }
    indices[0] = 0;
    using var created = edit.Commit();
    var prim = stage.GetPrim("/Plate");
    Check(prim.GetPrimvar("empty")!.GetIndices() is { Length: 0 }, "empty sidecar");
    var weight = prim.GetPrimvar("weight")!;
    using var flat = weight.ComputeFlattened();
    Check(flat.Copy<float>().SequenceEqual([3f, 4f, 1f, 2f]), "retained primvar buffers");
    using var replace = stage.Edit();
    replace.Prim("/Plate").SetPrimvar("weight", flat, "uniform");
    using var receipt = replace.Commit();
    Check(weight.GetIndices() is null, "block earlier indices");
    using var undo = stage.Undo(receipt);
    Check(weight.GetIndices()!.SequenceEqual([1, 0]), "restore indexing");
}

using (var stage = Stage.Open(args[1]))
{
    var prim = stage.GetPrim("/Root/Group/Mesh");
    var pv = prim.GetPrimvar("primvars:packed")!;
    Check(pv is { Indexed: true, ElementSize: 2, UnauthoredValuesIndex: 1, Interpolation: "faceVarying" },
        "primvar layout");
    Check(pv.GetIndices()!.SequenceEqual([2, 0, 1]), "indices");
    using var raw = pv.Attribute.ReadNumeric();
    using var flat = pv.ComputeFlattened();
    Check(raw.Copy<float>().SequenceEqual([10f, 20f, 30f, 40f, 50f, 60f]), "unexpanded values");
    Check(flat.Copy<float>().SequenceEqual([50f, 60f, 10f, 20f, 30f, 40f]), "element groups");
    Check(prim.GetPrimvar("tint") is null &&
        prim.GetPrimvars(inherited: true).Single(p => p.Name == "tint").Prim.Path == "/Root",
        "inherited source");
    Check(prim.GetPrimvar("blockedIndices")!.GetIndices() is null, "blocked indices");
    using var sampled = prim.GetPrimvar("animated")!.ComputeFlattened(1);
    Check(sampled.Copy<float>().SequenceEqual([2f, 3f]), "animated primvar");
}

MeshBuffers packed;
using (var stage = Stage.Open(Path.Combine(Path.GetDirectoryName(args[0])!, "geometry.usda")))
{
    var plate = stage.GetPrim("/Plate").AsMesh()!;
    Check(plate.Read().VertexCount == 4, "default vertex sharing");
    packed = plate.Read(uvSets: ["missing", "st1", "st", "st1"]);
}
Check(packed.VertexCount == 5 && packed.UvSets.Count == 1, "UV seam");
Check(packed.Colors is { Length: 15 } colors && colors[2] == 0.75f, "linear display color");
Check(packed.Ranges.SequenceEqual([new DrawRange("/Plate/Paint", 0, 3), new DrawRange(null, 3, 3)]),
    "subset index ranges");
Check(packed.TriangleFaces.SequenceEqual([1u, 0u]), "subset order");
var seam = packed.Indices.Select((v, i) => (Vertex: v, Face: packed.TriangleFaces[i / 3]))
    .Where(c => packed.VertexPoints[c.Vertex] == 2)
    .ToDictionary(c => c.Face, c => packed.UvSets["st1"][2 * c.Vertex]);
Check(seam[0] == 1 && seam[1] == 2, "source point across seam");

using (var stage = Stage.Open(Path.Combine(Path.GetDirectoryName(args[0])!, "navigation.usda")))
{
    var set = stage.GetDefaultPrim()!;
    Check(set.GetParent()?.Path == "/" && stage.GetPseudoRoot().GetParent() is null, "namespace root");
    Check(set.GetChildren().Select(p => p.Name).SequenceEqual(["Animated", "Plate"]), "default children");
    Check(set.GetChildren(includeAll: true).Select(p => p.Name)
        .SequenceEqual(["Animated", "Base", "Undeclared", "Off", "Plate"]), "populated children");
    var size = stage.GetAttribute("/Set/Animated.size")!;
    Check(size.GetTimeSamples().SequenceEqual([-0.5, 1.5]), "composed time samples");
    Check(size.ReadScalar(0.5).Value is Scalar.Real(4) && size.Prim.Name == "Animated", "interpolation");
    Check(set.GetAttribute("signal")!.GetConnections().Single() == "/Set.source", "attribute connection");
    var focus = set.GetRelationship("focus")!;
    Check(focus.GetTargets().Single() == "/Set.proxy" && focus.GetTargets(true).Single() == "/Set/Animated",
        "forwarded relationship");
    Check(set.GetAttribute("focus") is null && set.GetRelationship("source") is null, "property kind");
    Check(set.GetRelationships(true).Length == 2 && set.GetAttributes(true).Length == 2, "authored properties");
    Check(stage.Traverse("Mesh").Single().Name == "Plate", "filtered traversal");
}

using (var stage = Stage.Open(Path.Combine(Path.GetDirectoryName(args[0])!, "inspection.usda")))
{
    try
    {
        stage.Inspect();
        throw new InvalidOperationException("expected strict inspection to fail");
    }
    catch (LayerstackException error) when (error.Code == "bounds.failed") { }

    var rows = stage.Inspect(reportBoundsErrors: true);
    var broken = rows.Single(row => row.Path == "/World/Broken");
    Check(broken.BoundsError?.Code == "bounds.extent" && broken.WorldBounds is null, "unavailable bounds");
    Check(broken.MaterialBinding?.Target == "/World/Fabric" && broken.WorldTransform[12] == 5,
        "preserve material and transform");
    Check(rows.Single(row => row.Path == "/World/Empty") is { WorldBounds: null, BoundsError: null },
        "empty bounds are valid");
    Check(rows.Single(row => row.Path == "/World/Triangle").WorldBounds?.Maximum[0] == 6,
        "valid sibling after unavailable bounds");
}

using (var stage = Stage.Create("set/market.usda"))
{
    using (var discarded = stage.Edit())
        discarded.DefinePrim("/Unused");
    using var edit = stage.Edit();
    var roof = edit.DefineMesh("/Market/East/Roof");
    roof.AddReference("./canopy.usdc", "/Canopy");
    roof.Translate(2.25, 0, 0);
    roof.AddPayload("./detail.usda");
    roof.SetVariantSelection("finish", "oak");
    using (var value = NumericValue.Create("point3f[]", new float[] { 1, 2, 3 }))
        roof.Set("points", value);
    Check(stage.Prims().Length == 0, "uncommitted sessions have no effect");
    using var receipt = edit.Commit();
    Check(stage.PendingAssets().Select(a => a.Identifier).Order().SequenceEqual(
        ["set/canopy.usdc", "set/detail.usda"]), "anchored reference and payload");
    using var translation = stage.ReadNumeric(roof.Path + ".xformOp:translate");
    Check(translation.Copy<double>().SequenceEqual([2.25, 0, 0]), "authored translation");
    using var points = stage.ReadNumeric(roof.Path + ".points");
    Check(points.Copy<float>().SequenceEqual([1f, 2f, 3f]), "numeric snapshot retained until commit");
    try
    {
        roof.Translate(0, 0, 0);
        throw new InvalidOperationException("prim edit outlived session");
    }
    catch (ObjectDisposedException) { }
    using var undo = stage.Undo(receipt);
    Check(stage.Prims().Length == 0 && stage.PendingAssets().Length == 0, "undo whole session");
}

byte[] exported;
MeshBuffers mesh;
using (var stage = Stage.Open(args[0]))
using (var layer = stage.RootLayer())
{
    Check(stage.Prims().Select(prim => prim.Path).SequenceEqual(["/World", "/World/Plate"]), "composed prims");
    Check(stage.ReadScalar("/World.label").Value is Scalar.String("café"), "UTF-8 attribute");
    var schema = stage.InspectSchema("/World/Plate");
    Check(schema.TypeName == "FutureMesh" && schema.SchemaType == "Mesh" && schema.IsA("Imageable"),
        "effective schema and typed inheritance");
    Check(stage.InspectSchema("/World").HasApi("CollectionAPI", "render"), "applied API instance");
    Check(stage.RelationshipTargets("/World.renderTarget").SequenceEqual(["/World/Plate"]), "relationship targets");
    var visibility = schema.Properties.Single(p => p.Name == "visibility");
    Check(visibility.Flags.HasFlag(PropertyFlags.Authored | PropertyFlags.HasFallback), "authored declaration");
    Check(stage.GetValueSource("/World/Plate.visibility").Kind == ValueSourceKind.Fallback,
        "schema fallback on an authored declaration");
    Check(stage.SchemaDefinition("CollectionAPI").Properties.Any(p => p.Name.Contains("__INSTANCE_NAME__")),
        "registered API template");
    var plate = stage.GetPrim("/World/Plate");
    Check(stage.Traverse().Single(p => p.IsA("Mesh")).Path == plate.Path, "live traversal with fallback");
    Check(plate.WorldBounds()?.Maximum.SequenceEqual([1d, 1, 0]) == true, "aligned bounds");
    Check(plate.WorldTransform()[15] == 1 && plate.BoundMaterial() is null, "identity and unbound");
    var rows = stage.Inspect([plate.Path, "/World", plate.Path]);
    Check(rows.Length == 3 && rows[0].IsMesh && !rows[1].IsMesh && rows[2].Path == plate.Path,
        "preserve order and duplicates");
    Check(stage.Inspect([]).Length == 0 && stage.Inspect().Length == 2, "explicit empty selection");
    mesh = plate.AsMesh()!.Read();
    using var defaults = stage.ApplyDefaults(layer, new DefaultEdit("/World.weight", new Scalar.Real(14.5)));
    Check(stage.ReadScalar("/World.weight").Value is Scalar.Real(14.5), "authored scalar");
    Check(defaults.Target == layer.Id && defaults.WrittenLayers.SequenceEqual([layer.Id]), "target and writes");
    Check(defaults.Changes.Any(c => c.Path == "/World.weight") && !defaults.Load.HasErrors, "change receipt");
    var weight = defaults.Impact("/World.weight");
    Check(weight is { InfoOnly: true, Resynced: false } && weight.Fields.SequenceEqual(["default"]), "exact field");
    Check(defaults.Impact("/World").Affected && !defaults.Impact("/World/Plate").SubtreeAffected, "local change");
    using var undo = stage.Undo(defaults);
    Check(stage.ReadScalar("/World.weight").Value is Scalar.Real(2.5), "undo defaults");
    using var redo = stage.Undo(undo);
    Check(stage.ReadScalar("/World.weight").Value is Scalar.Real(14.5), "redo defaults");
    using var original = stage.ReadNumeric("/World/Plate.points");
    Check(original.Layout.TypeName == "point3f[]" && original.Layout.Components == 3, "USD role and layout");
    var xyz = original.Copy<float>();
    for (var i = 2; i < xyz.Length; i += 3)
        xyz[i] = 3f;
    using var lifted = original.WithComponents(xyz);
    Check(lifted.Layout == original.Layout, "replacement preserves USD role and storage");
    using var mixedValues = stage.ApplyValues(layer, new ValueEdit("/World/Plate.points", lifted),
        new ValueEdit("/World.weight", new Scalar.Real(32.0), time: 2));
    Check(stage.ReadMesh("/World/Plate").Positions[2] == 3f && original.Copy<float>()[2] == 0f,
        "independent mesh and numeric snapshots");
    Check(stage.ReadScalar("/World.weight", time: 2).Value is Scalar.Real(32.0), "mixed batch time sample");
    using var authored = stage.ApplyEdits(layer,
        new DefinePrimEdit("/New/Plate", "Mesh"),
        new CreateAttributeEdit("/New/Plate.score", "int"),
        new ValueEdit("/New/Plate.score", new Scalar.Signed(7)),
        new SetTargetsEdit("/New/Plate.link", "/World"),
        new ApplySchemaEdit("/New/Plate", "CollectionAPI", "draw"),
        new ValueEdit("/New/Plate.collection:draw:includeRoot", new Scalar.Boolean(true)),
        new ValueEdit("/New/Plate.points", lifted, time: 3));
    Check(stage.InspectSchema("/New/Plate").HasApi("CollectionAPI", "draw"), "authored API instance");
    Check(stage.ReadScalar("/New/Plate.collection:draw:includeRoot").Value is Scalar.Boolean(true),
        "authored applied schema property");
    Check(stage.ReadScalar("/New/Plate.score").Value is Scalar.Signed(7), "custom attribute");
    Check(stage.RelationshipTargets("/New/Plate.link").SequenceEqual(["/World"]), "explicit targets");
    try
    {
        using var rejected = stage.ApplyEdits(layer,
            new DefinePrimEdit("/Invalid"), new ValueEdit("/Invalid.missing", new Scalar.Signed(1)));
        throw new InvalidOperationException("accepted missing attribute");
    }
    catch (LayerstackException error) when (error.EditIndex == 1)
    {
        Check(!stage.Prims().Any(prim => prim.Path == "/Invalid"), "atomic rejection");
    }
    exported = stage.ExportLayer(layer, LayerFormat.Usdc);

    using var other = Stage.OpenBytes("other.usdc", exported);
    try
    {
        other.ApplyDefaults(layer, new DefaultEdit("/World.weight", new Scalar.Real(84.0)));
        throw new InvalidOperationException("accepted a foreign layer");
    }
    catch (LayerstackException error) when (error.Code == "layer.outside_stack")
    {
        Check(!error.EditApplied, "foreign layer must not apply");
    }
}
Check(mesh.VertexCount == 4 && mesh.Indices.SequenceEqual([0u, 1u, 2u, 0u, 2u, 3u]), "owned mesh buffers");
using (var reopened = Stage.OpenBytes("roundtrip.usdc", exported))
{
    Check(reopened.ReadScalar("/World.weight").Value is Scalar.Real(14.5), "USDC round trip");
    using var points = reopened.ReadNumeric("/New/Plate.points", time: 3);
    Check(points.Copy<float>()[2] == 3f, "time sample on a newly defined prim survives USDC round trip");
}

using (var stage = Stage.OpenBytes("set/scene.usda", """
    #usda 1.0
    def "Model" (prepend references = @./model.usda@</Part>) {}
    """u8))
{
    var request = stage.PendingAssets().Single();
    var pending = stage.AssetStatus().Single();
    Check(!pending.Unresolved && pending.Identifier == request.Identifier, "current dependency");
    Check(stage.OpenReport().Loaded.Length == 1 && stage.LocalLayers().Length == 1, "opening evidence");
    Check(request.Identifier == "set/model.usda", "dependency identifier");
    stage.SupplyAsset(request.Identifier, """
        #usda 1.0
        def "Part" {
            custom token material = "oak"
        }
        """u8.ToArray());
    var loaded = stage.LoadSupplied();
    Check(loaded.Loaded.Length == 1 && !loaded.HasErrors, "successful report");
    Check(stage.PendingAssets().Length == 0, "remaining dependencies");
    Check(stage.ReadScalar("/Model.material").Value is Scalar.Token("oak"), "supplied composition");
    using var selected = stage.LocalLayer("set/scene.usda");
    Check(selected.Identifier == "set/scene.usda", "select a local layer by identifier");
}
LoadReport mixed;
using (var stage = Stage.OpenBytes("set/root.usda", """
    #usda 1.0
    def "Good" (references = @./good.usda@</Part>) {}
    def "Bad" (references = @./bad.usda@</Part>) {}
    def "Missing" (references = @./missing.usda@</Part>) {}
    def "Later" (references = @./later.usda@</Part>) {}
    """u8))
{
    var good = "#usda 1.0\ndef \"Part\" {\n custom int answer = 42\n}\n"u8.ToArray();
    var bad = "#usda 1.0\ndef \"Part\" {\n float[] size = [1,\n}\n"u8.ToArray();
    stage.SupplyAsset("set/good.usda", good);
    stage.SupplyAsset("set/bad.usda", bad);
    stage.SupplyAsset("set/missing.usda", null);
    using var root = stage.RootLayer();
    using var edit = stage.ApplyEdits(root, new DefinePrimEdit("/Edited"));
    mixed = edit.Load;
    var unresolved = stage.AssetStatus().Single(asset => asset.Identifier == "set/missing.usda");
    Check(unresolved.Unresolved && unresolved.Reason == "io.not_found" && unresolved.Prims.SequenceEqual(["/Missing"]),
        "unresolved asset provenance");
    Check(mixed.HasErrors && mixed.Loaded.Length == 1 && mixed.Failures.Length == 2, "mixed report");
    var rejected = mixed.Failures.Single(item => item.Identifier == "set/bad.usda");
    var missing = mixed.Failures.Single(item => item.Identifier == "set/missing.usda");
    Check(rejected.Code == "io.rejected" && rejected.AssetPath == "./bad.usda" && rejected.Message.Length > 0,
        "rejected asset identity");
    Check(missing.Code == "io.not_found" && missing.AssetPath == "./missing.usda" && missing.Message.Length > 0,
        "confirmed missing asset identity");
    Check(rejected.Anchor is not null && rejected.Anchor == missing.Anchor, "authoring layer identity");
    var read = mixed.Reads.Single(item => item.Identifier == "set/good.usda");
    Check(read.Layer == mixed.Loaded[0] && read.Bytes == (ulong)good.Length && read.Prims == 1, "completed read");
    var failedRead = mixed.Reads.Single(item => item.Identifier == "set/bad.usda");
    Check(failedRead.Bytes == (ulong)bad.Length && failedRead.Prims == 0 && !mixed.Loaded.Contains(failedRead.Layer),
        "rejected read work");
    Check(mixed.Reads.All(item => item.StartMs is null && item.EndMs is null && item.OwnMs is null), "untimed reads");
    Check(mixed.Compositions.Sum(item => checked((long)item.Layers)) == 1 &&
        mixed.Compositions.All(item => item.StartMs is null && item.EndMs is null), "composition work");
    Check(mixed.Diagnostics.Length > 0 && mixed.Diagnostics.All(item => item.Identifier == "set/bad.usda" &&
        item.Member == "set/bad.usda" && item.IsError && item.Message.Contains("USDA parse error at bytes")), "import diagnostics");
    Check(stage.ReadScalar("/Good.answer").Value is Scalar.Signed(42), "successful layer composed despite rejection");
    Check(stage.PendingAssets().Single().Identifier == "set/later.usda", "unanswered stays pending");
    var waiting = stage.LoadSupplied();
    Check(!waiting.HasErrors && waiting.Loaded.Length == 0 && waiting.Reads.Length == 0 && waiting.Diagnostics.Length == 0,
        "report is per call");
    stage.SupplyAsset("set/later.usda", good);
    var later = stage.LoadSupplied();
    Check(!later.HasErrors && later.Loaded.Length == 1 && later.Loaded[0] != mixed.Loaded[0], "later batch");
    Check(stage.ReadScalar("/Later.answer").Value is Scalar.Signed(42), "later batch composed");
    var empty = stage.LoadSupplied();
    Check(empty.Loaded.Length == 0 && empty.Failures.Length == 0 && empty.Reads.Length == 0 &&
        empty.Compositions.Length == 0 && empty.Diagnostics.Length == 0, "empty batch");
}
Check(mixed.Failures[0].Message.Length > 0 && mixed.Diagnostics[0].Message.Length > 0, "report survives stage disposal");
Console.WriteLine("C#: traverse, author, round-trip USDC, supply assets and copy mesh buffers passed");
