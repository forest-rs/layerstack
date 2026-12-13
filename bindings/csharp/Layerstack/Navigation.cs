// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

using System.Runtime.CompilerServices;
using System.Runtime.InteropServices;

namespace Layerstack;

/// <summary>Snapshot of the six composed flags used for traversal.</summary>
public sealed record PrimStatus(bool Active, bool Loaded, bool Defined, bool Abstract, bool Instance, bool InstanceProxy);

/// <summary>Native instance roots sharing a prototype at the time of lookup.</summary>
public sealed record Prototype(IReadOnlyList<string> Instances);

public sealed partial class Stage
{
    private static uint TraversalFlags(bool includeAll, bool instanceProxies) =>
        (includeAll ? 1u : 0u) | (instanceProxies ? 2u : 0u);

    /// <summary>Depth-first traversal with optional schema filtering and instance expansion.</summary>
    public Prim[] Traverse(string? isA = null, bool includeAll = false, bool instanceProxies = false)
    {
        using var schema = new PinnedUtf8(isA ?? "");
        Native.Check(Native.Traverse(handle, schema.View, TraversalFlags(includeAll, instanceProxies),
            out var pointer, out var error), error);
        return CopyList(pointer, (path, _) => new Prim(this, path));
    }

    /// <summary>Native prototype groups in first-instance order. Indices are local to this snapshot.</summary>
    public Prototype[] GetPrototypes()
    {
        Native.Check(Native.Prototypes(handle, out var pointer, out var error), error);
        using var groups = new NativeHandle(pointer, Native.PrototypesFree);
        var result = new Prototype[checked((int)Native.PrototypesCount(groups))];
        for (int i = 0; i < result.Length; i++)
        {
            Native.Check(Native.PrototypeInstances(groups, (nuint)i, out var roots));
            using var borrowed = new NativeHandle(roots, static _ => { });
            result[i] = new(CopyList(borrowed, static (path, _) => path));
        }
        return result;
    }

    internal PrimStatus ReadStatus(string path)
    {
        using var text = new PinnedUtf8(path);
        Native.Check(Native.PrimStatus(handle, text.View, out var s, out var error), error);
        return new(s.Active != 0, s.Loaded != 0, s.Defined != 0, s.Abstract != 0,
            s.Instance != 0, s.InstanceProxy != 0);
    }

    /// <summary>The namespace root at /.</summary>
    public Prim GetPseudoRoot() => GetPrim("/");

    /// <summary>Resolve the root layer's default prim, if present.</summary>
    public Prim? GetDefaultPrim()
    {
        Native.Check(Native.DefaultPrim(handle, out var pointer, out var error), error);
        return CopyList(pointer, (path, _) => new Prim(this, path)).SingleOrDefault();
    }

    internal Prim[] Children(string path, bool includeAll, bool instanceProxies)
    {
        using var text = new PinnedUtf8(path);
        Native.Check(Native.Children(handle, text.View, TraversalFlags(includeAll, instanceProxies),
            out var pointer, out var error), error);
        return CopyList(pointer, (child, _) => new Prim(this, child));
    }

    private PropertyKind KindAt(string path)
    {
        using var text = new PinnedUtf8(path);
        Native.Check(Native.PropertyKind(handle, text.View, out var kind, out var error), error);
        return (PropertyKind)kind;
    }

    /// <summary>Look up an attribute by absolute property path.</summary>
    public PrimAttribute? GetAttribute(string path) =>
        KindAt(path) == PropertyKind.Attribute ? new PrimAttribute(this, path) : null;

    /// <summary>Look up a relationship by absolute property path.</summary>
    public PrimRelationship? GetRelationship(string path) =>
        KindAt(path) == PropertyKind.Relationship ? new PrimRelationship(this, path) : null;

    internal double[] TimeSamples(string path)
    {
        using var text = new PinnedUtf8(path);
        Native.Check(Native.TimeSamples(handle, text.View, out var pointer, out var error), error);
        using var times = new NumericValue(pointer);
        return times.Copy<double>();
    }

    internal string[] Connections(string path)
    {
        using var text = new PinnedUtf8(path);
        Native.Check(Native.AttributeConnections(handle, text.View, out var pointer, out var error), error);
        return CopyList(pointer, static (name, _) => name);
    }

    internal string[] ForwardedTargets(string path)
    {
        using var text = new PinnedUtf8(path);
        Native.Check(Native.ForwardedTargets(handle, text.View, out var pointer, out var error), error);
        return CopyList(pointer, static (name, _) => name);
    }
}

public sealed partial class Prim
{
    /// <summary>Last path component, empty for the pseudo-root.</summary>
    public string Name => Path[(Path.LastIndexOf('/') + 1)..];

    /// <summary>Return the parent, including the pseudo-root for top-level prims.</summary>
    public Prim? GetParent() => Path == "/" ? null : Stage.GetPrim(Path[..Math.Max(1, Path.LastIndexOf('/'))]);

    /// <summary>Read the composed traversal flags at this path.</summary>
    public PrimStatus GetStatus() => Stage.ReadStatus(Path);

    /// <summary>Read direct children. Opt into instance proxies to descend into instances.</summary>
    public Prim[] GetChildren(bool includeAll = false, bool instanceProxies = false) =>
        Stage.Children(Path, includeAll, instanceProxies);

    /// <summary>Snapshot effective type, applied APIs and composed property declarations.</summary>
    public SchemaSnapshot InspectSchema() => Stage.InspectSchema(Path);

    /// <summary>Look up an attribute by name.</summary>
    public PrimAttribute? GetAttribute(string name) => Stage.GetAttribute($"{Path}.{name}");

    /// <summary>Look up a relationship by name.</summary>
    public PrimRelationship? GetRelationship(string name) => Stage.GetRelationship($"{Path}.{name}");

    private IEnumerable<PropertyInfo> Properties(PropertyKind kind, bool authoredOnly) =>
        InspectSchema().Properties.Where(p => p.Kind == kind &&
            (!authoredOnly || p.Flags.HasFlag(PropertyFlags.Authored)));

    /// <summary>Return attributes in property order, optionally excluding unauthored declarations.</summary>
    public PrimAttribute[] GetAttributes(bool authoredOnly = false) =>
        Properties(PropertyKind.Attribute, authoredOnly).Select(p => new PrimAttribute(Stage, $"{Path}.{p.Name}")).ToArray();

    /// <summary>Return relationships in property order, optionally excluding unauthored declarations.</summary>
    public PrimRelationship[] GetRelationships(bool authoredOnly = false) =>
        Properties(PropertyKind.Relationship, authoredOnly).Select(p => new PrimRelationship(Stage, $"{Path}.{p.Name}")).ToArray();
}

/// <summary>A live property path on an open stage.</summary>
public abstract class PrimProperty
{
    private protected PrimProperty(Stage stage, string path) => (Stage, Path) = (stage, path);
    /// <summary>The stage used for each read.</summary>
    public Stage Stage { get; }
    /// <summary>Absolute property path.</summary>
    public string Path { get; }
    /// <summary>Property name including its USD namespace.</summary>
    public string Name => Path[(Path.LastIndexOf('.') + 1)..];
    /// <summary>Read a composed field or a colon-separated dictionary entry. Missing values return null.</summary>
    public MetadataValue? GetMetadata(string field, string keyPath = "") => Stage.GetMetadata(Path, field, keyPath);
    /// <summary>All authored property spec occurrences, including connections without values.</summary>
    public Opinion[] GetPropertyStack() => Stage.SpecStack(Path);
    /// <summary>Owning prim.</summary>
    public Prim Prim => new(Stage, Path[..Path.LastIndexOf('.')]);
}

/// <summary>A live attribute read from the stage at each call.</summary>
public sealed class PrimAttribute : PrimProperty
{
    internal PrimAttribute(Stage stage, string path) : base(stage, path) { }
    /// <summary>Read the scalar and its USD type.</summary>
    public AttributeValue ReadScalar(double? time = null) => Stage.ReadScalar(Path, time);
    /// <summary>Read an owned numeric snapshot. Dispose it after use.</summary>
    public NumericValue ReadNumeric(double? time = null) => Stage.ReadNumeric(Path, time);
    /// <summary>Prepare clips before reading. Supply pending identifiers and retry as needed.</summary>
    public ClipPreparation PrepareClipQuery(double? time = null, nuint maxLoads = 16, nuint maxDemands = 64)
        => Stage.PrepareClipQuery(Path, time, maxLoads, maxDemands);
    /// <summary>Copy the winning spline. Throws spline.not_found for other value sources.</summary>
    public Spline ReadSpline() => Stage.ReadSpline(Path);
    /// <summary>Copy a token array, preserving order and duplicate names.</summary>
    public string[] ReadTokens(double? time = null) => Stage.ReadTokens(Path, time);
    /// <summary>Explain a value at stage time without copying the value payload.</summary>
    public ValueExplanation Explain(double? time = null) => Stage.ExplainAttribute(Path, time);
    /// <summary>Explain how the attribute resolves.</summary>
    public ValueSource GetValueSource(double? time = null) => Stage.GetValueSource(Path, time);
    /// <summary>Ascending sample times in stage time, empty for an unsampled value.</summary>
    public double[] GetTimeSamples() => Stage.TimeSamples(Path);
    /// <summary>Composed connections in list order.</summary>
    public string[] GetConnections() => Stage.Connections(Path);
}

/// <summary>A live relationship read from the stage at each call.</summary>
public sealed class PrimRelationship : PrimProperty
{
    internal PrimRelationship(Stage stage, string path) : base(stage, path) { }
    /// <summary>Read direct targets or follow relationship chains.</summary>
    public string[] GetTargets(bool forwarded = false) =>
        forwarded ? Stage.ForwardedTargets(Path) : Stage.RelationshipTargets(Path);
}

[StructLayout(LayoutKind.Sequential)]
internal readonly record struct NativePrimStatus(uint Active, uint Loaded, uint Defined, uint Abstract,
    uint Instance, uint InstanceProxy);

internal static partial class Native
{
    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_stage_traverse")]
    internal static partial uint Traverse(NativeHandle stage, NativeString schema, uint flags,
        out nint result, out nint error);

    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_stage_prim_status")]
    internal static partial uint PrimStatus(NativeHandle stage, NativeString path,
        out NativePrimStatus result, out nint error);

    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_stage_prototypes")]
    internal static partial uint Prototypes(NativeHandle stage, out nint groups, out nint error);

    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_prototypes_count")]
    internal static partial nuint PrototypesCount(NativeHandle groups);

    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_prototypes_instances")]
    internal static partial uint PrototypeInstances(NativeHandle groups, nuint index, out nint roots);

    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_prototypes_free")]
    internal static partial void PrototypesFree(nint groups);

    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_stage_default_prim")]
    internal static partial uint DefaultPrim(NativeHandle stage,
        out nint result, out nint error);

    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_stage_prims_of_type")]
    internal static partial uint PrimsOfType(NativeHandle stage, NativeString schema,
        out nint result, out nint error);

    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_stage_children")]
    internal static partial uint Children(NativeHandle stage, NativeString path, uint all,
        out nint result, out nint error);

    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_stage_attribute_connections")]
    internal static partial uint AttributeConnections(NativeHandle stage, NativeString path,
        out nint result, out nint error);

    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_stage_forwarded_targets")]
    internal static partial uint ForwardedTargets(NativeHandle stage, NativeString path,
        out nint result, out nint error);

    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_stage_time_samples")]
    internal static partial uint TimeSamples(NativeHandle stage, NativeString path,
        out nint result, out nint error);

    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_stage_property_kind")]
    internal static partial uint PropertyKind(NativeHandle stage, NativeString path,
        out uint result, out nint error);
}
