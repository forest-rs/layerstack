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
var rig = edit.DefineSkelRoot("/Fish");
rig.MakeDefault();
var bindingEdit = rig.ApplySkelBinding();
bindingEdit.Skeleton.SetTargets("/Fish/Spine");
bindingEdit.AnimationSource.SetTargets("/Fish/Swim");

var spine = edit.DefineSkeleton("/Fish/Spine");
spine.Joints.Set(["body"]);
double[] identity = [1, 0, 0, 0,  0, 1, 0, 0,  0, 0, 1, 0,  0, 0, 0, 1];
spine.BindTransforms.Set(identity);
spine.RestTransforms.Set(identity);

// One moving joint carries the whole fin. Only the tip bends.
var fin = edit.DefineMesh("/Fish/Fin");
fin.Points.Set([Vector3.Zero, Vector3.UnitX, Vector3.UnitY]);
fin.FaceVertexCounts.Set([3]);
fin.FaceVertexIndices.Set([0, 1, 2]);
var skin = fin.ApplySkelBinding();
using var joint = NumericValue.Create("int[]", new[] { 0 });
using var full = NumericValue.Create("float[]", new[] { 1f });
fin.SetPrimvar("skel:jointIndices", joint, "constant");
fin.SetPrimvar("skel:jointWeights", full, "constant");
skin.BlendShapes.Set(["bend"]);
skin.BlendShapeTargets.SetTargets("/Fish/Bend");
var bend = edit.DefineBlendShape("/Fish/Bend");
bend.PointIndices.Set([2]);
bend.Offsets.Set([2 * Vector3.UnitZ]);

var swim = edit.DefineSkelAnimation("/Fish/Swim");
swim.Joints.Set(["body"]);
swim.BlendShapes.Set(["bend"]);
swim.Rotations.Set([0, 0, 0, 1]);
swim.Scales.Set([(Half)1, (Half)1, (Half)1]);
swim.Translations.Set([Vector3.Zero], time: 1);
swim.Translations.Set([2 * Vector3.UnitX], time: 25);
swim.BlendShapeWeights.Set([0], time: 1);
swim.BlendShapeWeights.Set([1], time: 25);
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
