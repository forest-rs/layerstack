// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

using System.Numerics;
using Layerstack;

if (args.Length != 1)
{
    Console.Error.WriteLine("Usage: CameraMove MARKET_DIRECTORY");
    return 2;
}

string input = Path.Combine(args[0], "market.usda");
string output = Path.Combine(args[0], "shot.usdc");
using var stage = Stage.Open(input);
using var root = stage.RootLayer();
if (stage.OpenReport().HasErrors || stage.AssetStatus().Length != 0)
    throw new InvalidDataException("The market needs its shared canopy asset");

// Compute camera marks from composed bounds. The two stalls use the same
// canopy, but only the east roof has a local height override.
string[] subjects = ["/Market/West/Roof", "/Market/East/Roof"];
var marks = subjects.Select(path =>
{
    var bounds = stage.GetPrim(path).WorldBounds() ?? throw new InvalidDataException(path);
    double Center(int axis) => (bounds.Minimum[axis] + bounds.Maximum[axis]) / 2;
    return new Vector3((float)Center(0), (float)Center(1), (float)bounds.Maximum[2] + 10);
}).ToArray();

const string cameraPath = "/Shot/Camera";
using var edit = stage.Edit();
var shot = edit.DefineXform("/Shot");
// Keep shot tracking data in a namespaced part of customData. A later
// edit can update production:take without claiming unrelated entries.
shot.SetMetadata("customData", new DictionaryValue(new Dictionary<string, MetadataValue>
{
    ["move"] = new AttributeValue("token", new Scalar.Token("westToEast")),
    ["take"] = new AttributeValue("int", new Scalar.Signed(1)),
}), "production");
shot.ApplyApi("CollectionAPI", "subjects");
shot.SetTargets("collection:subjects:includes", subjects);
var camera = edit.DefinePrim(cameraPath, "Camera");
var fill = edit.DefinePrim("/Shot/Fill", "DistantLight");
fill.Set("inputs:intensity", new Scalar.Real(2));
camera.Set("focalLength", new Scalar.Real(35));
for (int i = 0; i < marks.Length; ++i)
{
    var mark = marks[i];
    double time = 1 + 24 * i;
    camera.Translate(mark.X, mark.Y, mark.Z, time);
    camera.Set("focalLength", new Scalar.Real(35 + 10 * i), time);
}

// Store the original camera marks so a later script can compare or reuse them.
using var positions = NumericValue.Create("point3f[]", marks);
edit.Add(new CreateAttributeEdit("/Shot.cameraMarks", "point3f[]"));
shot.Set("cameraMarks", positions);
using var take = edit.Commit();
if (!take.Impact(cameraPath).Resynced || take.Impact("/Market").SubtreeAffected)
    throw new InvalidOperationException("Unexpected change outside the shot");

using var inverse = stage.Undo(take);
if (stage.Prims().Any(p => p.Path == "/Shot"))
    throw new InvalidOperationException("Undo left the shot behind");
using var restored = stage.Undo(inverse);
if (!stage.Validate(["MeshTopology"], prim: "/Market", subtree: true).Valid)
    throw new InvalidDataException("Invalid market geometry");

// Keep the output beside the input so ./canopy.usdc still resolves.
File.WriteAllBytes(output, stage.ExportLayer(root, LayerFormat.Usdc));
using var reopened = Stage.Open(output);
var lens = reopened.GetPrim(cameraPath).GetAttribute("focalLength")!;
var scene = reopened.GetPrim("/Shot");
using var savedMarks = reopened.ReadNumeric("/Shot.cameraMarks");
if (reopened.OpenReport().HasErrors || reopened.AssetStatus().Length != 0 ||
    scene.GetMetadata("customData", "production:take") is not AttributeValue("int", Scalar.Signed(1)) ||
    !scene.InspectSchema().HasApi("CollectionAPI", "subjects") ||
    !scene.GetRelationship("collection:subjects:includes")!.GetTargets().SequenceEqual(subjects) ||
    !savedMarks.Copy<Vector3>().SequenceEqual(marks) ||
    !lens.GetTimeSamples().SequenceEqual([1d, 25d]) ||
    lens.ReadScalar(13).Value is not Scalar.Real(40))
    throw new InvalidDataException("The saved shot did not round-trip");
Console.WriteLine($"Saved {output}. Camera moves from west to east over 24 time codes.");
return 0;
