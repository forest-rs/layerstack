// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

using System.Numerics;
using Layerstack;

if (args.Length != 1)
{
    Console.Error.WriteLine("Usage: AnimateFin OUTPUT.usdc");
    return 2;
}

using var stage = Stage.Create("fin.usdc");
using var root = stage.RootLayer();
using var edit = stage.Edit();
edit.SetTiming(1, 25, timeCodesPerSecond: 24, framesPerSecond: 24);
var rig = edit.DefinePrim("/Fish", "SkelRoot");
rig.MakeDefault();
rig.ApplyApi("SkelBindingAPI");
rig.SetTargets("skel:skeleton", "/Fish/Spine");
rig.SetTargets("skel:animationSource", "/Fish/Swim");

var spine = edit.DefinePrim("/Fish/Spine", "Skeleton");
spine.SetTokens("joints", ["body"]);
using var identity = NumericValue.Create("matrix4d[]", new double[] {
    1, 0, 0, 0,  0, 1, 0, 0,  0, 0, 1, 0,  0, 0, 0, 1 });
spine.Set("bindTransforms", identity);
spine.Set("restTransforms", identity);

// One moving joint carries the whole fin. Only the tip bends.
var fin = edit.DefineMesh("/Fish/Fin");
fin.ApplyApi("SkelBindingAPI");
using var points = NumericValue.Create("point3f[]", new[] { Vector3.Zero, Vector3.UnitX, Vector3.UnitY });
using var counts = NumericValue.Create("int[]", new[] { 3 });
using var indices = NumericValue.Create("int[]", new[] { 0, 1, 2 });
using var joint = NumericValue.Create("int[]", new[] { 0 });
using var full = NumericValue.Create("float[]", new[] { 1f });
fin.Set("points", points);
fin.Set("faceVertexCounts", counts);
fin.Set("faceVertexIndices", indices);
fin.SetPrimvar("skel:jointIndices", joint, "constant");
fin.SetPrimvar("skel:jointWeights", full, "constant");
fin.SetTokens("skel:blendShapes", ["bend"]);
fin.SetTargets("skel:blendShapeTargets", "/Fish/Bend");
var bend = edit.DefinePrim("/Fish/Bend", "BlendShape");
using var tip = NumericValue.Create("int[]", new[] { 2 });
using var offsets = NumericValue.Create("vector3f[]", new[] { 2 * Vector3.UnitZ });
bend.Set("pointIndices", tip);
bend.Set("offsets", offsets);

var swim = edit.DefinePrim("/Fish/Swim", "SkelAnimation");
swim.SetTokens("joints", ["body"]);
swim.SetTokens("blendShapes", ["bend"]);
using var start = NumericValue.Create("float3[]", new[] { Vector3.Zero });
using var end = NumericValue.Create("float3[]", new[] { 2 * Vector3.UnitX });
using var rotation = NumericValue.Create("quatf[]", new float[] { 0, 0, 0, 1 });
using var scale = NumericValue.Create("half3[]", new Half[] { (Half)1, (Half)1, (Half)1 });
using var flat = NumericValue.Create("float[]", new[] { 0f });
swim.Set("rotations", rotation);
swim.Set("scales", scale);
swim.Set("translations", start, time: 1);
swim.Set("translations", end, time: 25);
swim.Set("blendShapeWeights", flat, time: 1);
swim.Set("blendShapeWeights", full, time: 25);
using var receipt = edit.Commit();

// Read back through USDC. Reuse the same caller-owned buffer for every frame.
var data = stage.ExportLayer(root, LayerFormat.Usdc);
using var replay = Stage.OpenBytes("fin.usdc", data);
if (replay.GetTiming() != new Timing(1, 25, 24, 24, true))
    throw new InvalidDataException("Lost playback range");
var mesh = replay.GetPrim("/Fish/Fin");
var binding = mesh.GetSkinning();
var skeleton = replay.GetPrim(binding.Skeleton);
if (skeleton.GetJoints().Single().Name != "body" || mesh.GetBlendShapes().Single().Name != "bend")
    throw new InvalidDataException("Lost rig bindings");
var positions = new Vector3[3];
foreach (int frame in new[] { 1, 13, 25 })
{
    using var pose = mesh.DeformedPoints(frame);
    pose.CopyTo(positions.AsSpan());
    float distance = (frame - 1) / 12f;
    if (positions[2] != new Vector3(distance, 1, distance))
        throw new InvalidDataException($"Unexpected tip at {frame} = {positions[2]}");
    Console.WriteLine($"Frame {frame,2}   fin tip {positions[2]}");
}
File.WriteAllBytes(args[0], data);
return 0;
