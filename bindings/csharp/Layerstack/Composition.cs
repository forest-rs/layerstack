// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

using System.Runtime.CompilerServices;
using System.Runtime.InteropServices;

namespace Layerstack;

/// <summary>Read-only source identity. The numeric ID belongs to this document.</summary>
public readonly record struct LayerIdentity(ulong Id, string? Identifier);

/// <summary>Layer occurrence. Stage time is layer time times Scale plus Offset.</summary>
public readonly record struct ArcLayer(LayerIdentity Layer, double Offset, double Scale);

/// <summary>One prim index node. Parent indexes the same snapshot, or is null at the root.
/// Stack identifies the root layer. AuthoringLayer identifies the surviving reference or payload.</summary>
public sealed record CompositionArc(string Kind, string Site, LayerIdentity Stack, ArcLayer[] Layers,
    int? Parent, bool Implied, string? AssetPath, LayerIdentity? AuthoringLayer);

/// <summary>One composed set, its selection and available choices.</summary>
public sealed record VariantSet(string Name, string? Selection, string[] Choices);

public sealed partial class Prim
{
    /// <summary>Read the composed prim index strongest first, including local opinions.</summary>
    public CompositionArc[] GetCompositionArcs() => Stage.CompositionArcs(Path);

    /// <summary>Read composed choices and selections keyed by variant set name.</summary>
    public IReadOnlyDictionary<string, VariantSet> GetVariantSets() => Stage.VariantSets(Path);
}

public sealed partial class Stage
{
    internal CompositionArc[] CompositionArcs(string path)
    {
        using var name = new PinnedUtf8(path);
        Native.Check(Native.CompositionArcs(handle, name.View, out var pointer, out var error), error);
        using var owner = new NativeHandle(pointer, Native.ArcsFree);
        var arcs = new CompositionArc[checked((int)Native.ArcsCount(owner))];
        for (int i = 0; i < arcs.Length; i++)
        {
            Native.Check(Native.ArcsGet(owner, (nuint)i, out var row));
            var layers = new ArcLayer[checked((int)row.Layers)];
            for (int j = 0; j < layers.Length; j++)
            {
                Native.Check(Native.ArcsLayer(owner, (nuint)i, (nuint)j, out var item));
                layers[j] = new(item.Layer.Copy(), item.Offset, item.Scale);
            }
            arcs[i] = new(row.Kind.Decode(), row.Site.Decode(), row.Stack.Copy(), layers,
                row.Parent == nuint.MaxValue ? null : checked((int)row.Parent), row.Implied != 0,
                row.HasAsset == 0 ? null : row.Asset.Decode(), row.HasAuthor == 0 ? null : row.Author.Copy());
        }
        return arcs;
    }

    internal IReadOnlyDictionary<string, VariantSet> VariantSets(string path)
    {
        using var name = new PinnedUtf8(path);
        Native.Check(Native.VariantSets(handle, name.View, out var pointer, out var error), error);
        using var owner = new NativeHandle(pointer, Native.VariantsFree);
        var sets = new Dictionary<string, VariantSet>();
        nuint count = Native.VariantsCount(owner);
        for (nuint i = 0; i < count; i++)
        {
            Native.Check(Native.VariantsGet(owner, i, out var row));
            string key = row.Name.Decode();
            sets.Add(key, new(key, row.Selected == 0 ? null : row.Selection.Decode(), Paths(row.Choices)));
        }
        return sets;
    }
}

[StructLayout(LayoutKind.Sequential)]
internal readonly record struct NativeIdentity(ulong Id, NativeString Identifier)
{
    internal LayerIdentity Copy() => new(Id, Identifier.Length == 0 ? null : Identifier.Decode());
}

[StructLayout(LayoutKind.Sequential)]
internal readonly record struct NativeArc(NativeString Kind, NativeString Site, NativeIdentity Stack,
    NativeIdentity Author, NativeString Asset, nuint Parent, nuint Layers, uint Implied, uint HasAsset, uint HasAuthor);

[StructLayout(LayoutKind.Sequential)]
internal readonly record struct NativeArcLayer(NativeIdentity Layer, double Offset, double Scale);

[StructLayout(LayoutKind.Sequential)]
internal readonly record struct NativeVariantSet(NativeString Name, NativeString Selection, nint Choices, uint Selected);

internal static partial class Native
{
    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_stage_composition_arcs")]
    internal static partial uint CompositionArcs(NativeHandle stage, NativeString path, out nint result, out nint error);

    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_arcs_count")]
    internal static partial nuint ArcsCount(NativeHandle owner);

    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_arcs_get")]
    internal static partial uint ArcsGet(NativeHandle owner, nuint index, out NativeArc row);

    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_arcs_layer")]
    internal static partial uint ArcsLayer(NativeHandle owner, nuint index, nuint layer, out NativeArcLayer row);

    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_arcs_free")]
    internal static partial void ArcsFree(nint owner);

    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_stage_variant_sets")]
    internal static partial uint VariantSets(NativeHandle stage, NativeString path, out nint result, out nint error);

    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_variants_count")]
    internal static partial nuint VariantsCount(NativeHandle owner);

    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_variants_get")]
    internal static partial uint VariantsGet(NativeHandle owner, nuint index, out NativeVariantSet row);

    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_variants_free")]
    internal static partial void VariantsFree(nint owner);
}
