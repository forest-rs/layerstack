// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

using Layerstack;

if (args.Length != 1 || !args[0].EndsWith(".usdc", StringComparison.Ordinal))
{
    Console.Error.WriteLine("Usage: Canopy OUTPUT.usdc");
    return 2;
}

// Build a barrel vault in local coordinates, with Y up. Each pair of
// vertices runs from the back to the front of the market stall.
const int panels = 12;
const float halfWidth = 2, halfDepth = 1.5f, eaves = 2.5f, rise = 1;
var xyz = new List<float>();
var indices = new List<int>();
for (int i = 0; i <= panels; i++)
{
    float u = 2f * i / panels - 1;
    float x = halfWidth * u, y = eaves + rise * (1 - u * u);
    xyz.AddRange([x, y, -halfDepth, x, y, halfDepth]);
    if (i < panels)
    {
        int back = 2 * i;
        indices.AddRange([back, back + 1, back + 3, back + 2]);
    }
}

using var stage = Stage.Create(Path.GetFileName(args[0]));
using var root = stage.RootLayer();
using var points = NumericValue.Create("point3f[]", xyz.ToArray());
using var counts = NumericValue.Create("int[]", Enumerable.Repeat(4, panels).ToArray());
using var corners = NumericValue.Create("int[]", indices.ToArray());
using var extent = NumericValue.Create("float3[]", new float[] {
    -halfWidth, eaves, -halfDepth, halfWidth, eaves + rise, halfDepth
});

// The two stripe colors (#a4dfc8 and #15786f) are stored as linear RGB.
// One palette index per panel gives both of its triangles the same color.
static float Linear(int channel)
{
    float x = channel / 255f;
    return x <= 0.04045f ? x / 12.92f : MathF.Pow((x + 0.055f) / 1.055f, 2.4f);
}
using var palette = NumericValue.Create("color3f[]", new float[] {
    Linear(164), Linear(223), Linear(200), Linear(21), Linear(120), Linear(111)
});

// The Mesh schema supplies the attribute declarations in this same edit.
using var edit = stage.Edit();
edit.SetUpAxis("Y");
edit.SetMetersPerUnit(1);
var canopy = edit.DefineMesh("/Canopy");
canopy.MakeDefault();
canopy.Set("points", points);
canopy.Set("faceVertexCounts", counts);
canopy.Set("faceVertexIndices", corners);
canopy.Set("extent", extent);
canopy.SetPrimvar("displayColor", palette, "uniform", Enumerable.Range(0, panels).Select(i => i % 2).ToArray());
canopy.Set("subdivisionScheme", new Scalar.Token("none"));
canopy.Set("doubleSided", new Scalar.Boolean(true));
using var receipt = edit.Commit();

var mesh = stage.ReadMesh("/Canopy");
File.WriteAllBytes(args[0], stage.ExportLayer(root, LayerFormat.Usdc));
Console.WriteLine($"{root.Identifier}  {panels} panels, {mesh.Indices.Length / 3} triangles");
return 0;
