// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

using System.Runtime.CompilerServices;
using System.Runtime.InteropServices;

namespace Layerstack;

/// <summary>Axis-aligned world range including visible default-purpose descendants.</summary>
public sealed record Bounds3d(double[] Minimum, double[] Maximum);

/// <summary>The winning relationship and target, retained even for dangling bindings.</summary>
public sealed record MaterialBinding(string Relationship, string Target, bool Resolved);

/// <summary>Detached scene data. The row-major matrix uses row vectors.</summary>
public sealed record PrimInspection(string Path, string TypeName, bool IsMesh,
    double[] WorldTransform, Bounds3d? WorldBounds, MaterialBinding? MaterialBinding);

/// <summary>A live stage path. Reads observe later edits and require an open stage.</summary>
public sealed class Prim
{
    internal Prim(Stage stage, string path) => (Stage, Path) = (stage, path);

    /// <summary>The stage used for each read.</summary>
    public Stage Stage { get; }
    /// <summary>Absolute scene path.</summary>
    public string Path { get; }

    /// <summary>Test typed schema ancestry, including fallback prim types.</summary>
    public bool IsA(string schema) => Stage.IsA(Path, schema);

    /// <summary>Return a mesh reader if this prim currently conforms to Mesh.</summary>
    public Mesh? AsMesh() => IsA("Mesh") ? new Mesh(this) : null;

    /// <summary>Sixteen row-major doubles. Translation occupies elements 12 through 14.</summary>
    public double[] WorldTransform(double? time = null) =>
        Stage.ReadRows([Path], InspectFields.Transform, time, "")[0].WorldTransform;

    /// <summary>Aligned world range or null for an empty bound.</summary>
    public Bounds3d? WorldBounds(double? time = null) =>
        Stage.ReadRows([Path], InspectFields.Bounds, time, "")[0].WorldBounds;

    /// <summary>Read the winning binding, including unresolved targets.</summary>
    public MaterialBinding? MaterialBinding(string purpose = "") =>
        Stage.ReadRows([Path], InspectFields.Material, null, purpose)[0].MaterialBinding;

    /// <summary>Return the resolved Material, if any.</summary>
    public Prim? BoundMaterial(string purpose = "") =>
        MaterialBinding(purpose) is { Resolved: true } binding ? new Prim(Stage, binding.Target) : null;
}

/// <summary>Live mesh reader returned by Prim.AsMesh().</summary>
public sealed class Mesh
{
    internal Mesh(Prim prim) => Prim = prim;
    /// <summary>The prim providing the mesh.</summary>
    public Prim Prim { get; }
    /// <summary>Extract packed triangle buffers at the requested time.</summary>
    public MeshBuffers Read(double? time = null) => Prim.Stage.ReadMesh(Prim.Path, time);
}

[Flags]
internal enum InspectFields : uint { Transform = 1, Bounds = 2, Material = 4, Traverse = 8 }

public sealed partial class Stage
{
    /// <summary>Capture traversal order now and return live prim handles.</summary>
    public Prim[] Traverse() => Array.ConvertAll(Prims(), p => new Prim(this, p.Path));

    /// <summary>Look up a live prim. Missing paths throw LayerstackException.</summary>
    public Prim GetPrim(string path)
    {
        ReadRows([path], 0, null, "");
        return new Prim(this, path);
    }

    /// <summary>Snapshot one revision in path order or the default traversal if omitted.
    /// An empty list selects nothing. Purpose selects the material binding.</summary>
    public PrimInspection[] Inspect(IReadOnlyList<string>? paths = null, double? time = null,
        string purpose = "") =>
        ReadRows(paths, InspectFields.Transform | InspectFields.Bounds | InspectFields.Material, time, purpose);

    private static void RequireInspection()
    {
        if ((Native.AbiFeatures() & 32) == 0)
            throw new NotSupportedException("Scene inspection requires Layerstack ABI 1.3 or later.");
    }

    internal bool IsA(string path, string schema)
    {
        RequireInspection();
        using var name = new PinnedUtf8(path);
        using var type = new PinnedUtf8(schema);
        Native.Check(Native.PrimIsA(handle, name.View, type.View, out var result, out var error), error);
        return result != 0;
    }

    internal unsafe PrimInspection[] ReadRows(IReadOnlyList<string>? paths, InspectFields fields,
        double? time, string purpose)
    {
        RequireInspection();
        using var token = new PinnedUtf8(purpose);
        if (paths is null) fields |= InspectFields.Traverse;
        var names = new NativeString[paths?.Count ?? 0];
        var owners = new PinnedUtf8[names.Length];
        nint pointer;
        try
        {
            for (int i = 0; i < names.Length; i++)
            {
                owners[i] = new PinnedUtf8(paths![i]);
                names[i] = owners[i].View;
            }
            fixed (NativeString* first = names)
                Native.Check(Native.Inspect(handle, first, (nuint)names.Length, (uint)fields,
                    NativeTime.From(time), token.View, out pointer, out var error), error);
        }
        finally
        {
            foreach (var owner in owners) owner?.Dispose();
        }

        using var snapshot = new NativeHandle(pointer, Native.InspectionFree);
        var rows = new PrimInspection[checked((int)Native.InspectionCount(snapshot))];
        for (int i = 0; i < rows.Length; i++)
        {
            Native.Check(Native.InspectionGet(snapshot, (nuint)i, out var row));
            rows[i] = row.Copy();
        }
        return rows;
    }
}

[StructLayout(LayoutKind.Sequential)]
internal readonly struct NativePrimView
{
    internal readonly NativeString Path, TypeName, Relationship, Target;
    internal readonly nint Transform, Bounds;
    internal readonly uint IsMesh, Resolved;

    internal unsafe PrimInspection Copy() => new(Path.Decode(), TypeName.Decode(), IsMesh != 0,
        Transform == 0 ? [] : new ReadOnlySpan<double>((void*)Transform, 16).ToArray(),
        Bounds == 0 ? null : new Bounds3d(new ReadOnlySpan<double>((void*)Bounds, 3).ToArray(),
            new ReadOnlySpan<double>((double*)Bounds + 3, 3).ToArray()),
        Relationship.Length == 0 ? null : new MaterialBinding(Relationship.Decode(), Target.Decode(), Resolved != 0));
}

internal static partial class Native
{
    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_stage_prim_is_a")]
    internal static partial uint PrimIsA(NativeHandle stage, NativeString path, NativeString schema,
        out uint result, out nint error);

    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_stage_inspect")]
    internal static unsafe partial uint Inspect(NativeHandle stage, NativeString* paths, nuint count,
        uint flags, NativeTime time, NativeString purpose, out nint snapshot, out nint error);

    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_inspection_count")]
    internal static partial nuint InspectionCount(NativeHandle snapshot);

    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_inspection_get")]
    internal static partial uint InspectionGet(NativeHandle snapshot, nuint index, out NativePrimView view);

    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_inspection_free")]
    internal static partial void InspectionFree(nint snapshot);
}
