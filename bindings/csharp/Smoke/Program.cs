// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

using Layerstack;

static void Check(bool condition, string message)
{
    if (!condition)
        throw new InvalidOperationException(message);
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
    mesh = stage.ReadMesh("/World/Plate");
    stage.ApplyDefaults(layer, new DefaultEdit("/World.weight", new Scalar.Real(14.5)));
    Check(stage.ReadScalar("/World.weight").Value is Scalar.Real(14.5), "authored scalar");
    using var original = stage.ReadNumeric("/World/Plate.points");
    Check(original.Layout.TypeName == "point3f[]" && original.Layout.Components == 3, "USD role and layout");
    var xyz = original.Copy<float>();
    for (var i = 2; i < xyz.Length; i += 3)
        xyz[i] = 3f;
    using var lifted = NumericValue.Create("point3f[]", xyz);
    stage.ApplyValues(layer, new ValueEdit("/World/Plate.points", lifted),
        new ValueEdit("/World.weight", new Scalar.Real(32.0), time: 2));
    Check(stage.ReadMesh("/World/Plate").Positions[2] == 3f && original.Copy<float>()[2] == 0f,
        "independent mesh and numeric snapshots");
    Check(stage.ReadScalar("/World.weight", time: 2).Value is Scalar.Real(32.0), "mixed batch time sample");
    stage.ApplyEdits(layer,
        new DefinePrimEdit("/New/Plate", "Mesh"),
        new ApplySchemaEdit("/New/Plate", "CollectionAPI", "draw"),
        new ValueEdit("/New/Plate.collection:draw:includeRoot", new Scalar.Boolean(true)),
        new ValueEdit("/New/Plate.points", lifted, time: 3));
    Check(stage.InspectSchema("/New/Plate").HasApi("CollectionAPI", "draw"), "authored API instance");
    Check(stage.ReadScalar("/New/Plate.collection:draw:includeRoot").Value is Scalar.Boolean(true),
        "authored applied schema property");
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
    Check(request.Identifier == "set/model.usda", "dependency identifier");
    stage.SupplyAsset(request.Identifier, """
        #usda 1.0
        def "Part" {
            custom token material = "oak"
        }
        """u8.ToArray());
    stage.LoadSupplied();
    Check(stage.PendingAssets().Length == 0, "remaining dependencies");
    Check(stage.ReadScalar("/Model.material").Value is Scalar.Token("oak"), "supplied composition");
    using var selected = stage.LocalLayer("set/scene.usda");
    Check(selected.Identifier == "set/scene.usda", "select a local layer by identifier");
}
Console.WriteLine("C#: traverse, author, round-trip USDC, supply assets and copy mesh buffers passed");
