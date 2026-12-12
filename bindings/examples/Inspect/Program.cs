// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

using System.Text.Json;
using Layerstack;

if (args.Length != 1)
{
    Console.Error.WriteLine("Usage: Inspect SCENE");
    return 2;
}

using var stage = Stage.Open(args[0]);
var load = stage.OpenReport();
var assets = stage.AssetStatus();
if (load.HasErrors || assets.Length != 0)
{
    Console.Error.WriteLine(JsonSerializer.Serialize(new { load.Failures, load.Diagnostics, assets }));
    return 1;
}

// Keep unresolved bindings visible. A target can exist without being a Material.
var meshes = stage.Inspect(reportBoundsErrors: true).Where(row => row.IsMesh).Select(row => new
{
    path = row.Path,
    matrix = row.WorldTransform,
    min = row.WorldBounds?.Minimum,
    max = row.WorldBounds?.Maximum,
    boundsError = row.BoundsError is { } error ? new { code = error.Code, message = error.Message } : null,
    target = row.MaterialBinding?.Target,
    resolved = row.MaterialBinding?.Resolved
});
Console.WriteLine(JsonSerializer.Serialize(meshes, new JsonSerializerOptions { WriteIndented = true }));
return 0;
