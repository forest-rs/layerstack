// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

using System.Runtime.CompilerServices;
using System.Runtime.InteropServices;

namespace Layerstack;

public sealed partial class Stage
{
    /// <summary>Return live prim handles in default traversal order, optionally filtered by schema.</summary>
    public Prim[] Traverse(string? isA = null)
    {
        nint pointer, error;
        if (isA is null)
            Native.Check(Native.Prims(handle, out pointer, out error), error);
        else
        {
            using var schema = new PinnedUtf8(isA);
            Native.Check(Native.PrimsOfType(handle, schema.View, out pointer, out error), error);
        }
        return CopyList(pointer, (path, _) => new Prim(this, path));
    }

    /// <summary>The namespace root at /.</summary>
    public Prim GetPseudoRoot() => GetPrim("/");

    /// <summary>Resolve the root layer's default prim, if present.</summary>
    public Prim? GetDefaultPrim()
    {
        Native.Check(Native.DefaultPrim(handle, out var pointer, out var error), error);
        return CopyList(pointer, (path, _) => new Prim(this, path)).SingleOrDefault();
    }

    internal Prim[] Children(string path, bool includeAll)
    {
        using var text = new PinnedUtf8(path);
        Native.Check(Native.Children(handle, text.View, includeAll ? 1u : 0u, out var pointer, out var error), error);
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

    /// <summary>Default children in composed order, or every populated child.</summary>
    public Prim[] GetChildren(bool includeAll = false) => Stage.Children(Path, includeAll);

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

internal static partial class Native
{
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
