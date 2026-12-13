// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

using System.Runtime.CompilerServices;
using System.Runtime.InteropServices;

namespace Layerstack;

/// <summary>An owned path and time mapping. Keep it open until the edit commits.</summary>
public sealed class EditTarget : IDisposable
{
    private readonly Stage stage;
    internal NativeHandle Handle { get; }

    internal EditTarget(Stage stage, nint pointer)
    {
        this.stage = stage;
        Handle = new(pointer, Native.EditTargetFree);
    }

    /// <summary>Return an independently owned handle to the layer receiving edits.</summary>
    public Layer GetLayer()
    {
        Native.Check(Native.EditTargetLayer(Handle, out var pointer, out var error), error);
        return new Layer(pointer);
    }

    /// <summary>Map a stage prim or property path. Returns null outside this target.</summary>
    public string? MapToSpecPath(string path) => stage.MapToSpecPath(this, path);

    /// <summary>Begin an edit through this mapping. Use stage paths and time codes.</summary>
    public EditSession Edit() => new(stage, null, this);

    public void Dispose() => Handle.Dispose();
}

public sealed partial class Prim
{
    /// <summary>Find the matching arc occurrence on this prim. Layer zero is strongest.</summary>
    public EditTarget GetArcEditTarget(CompositionArc arc, int layerIndex = 0) =>
        Stage.ArcEditTarget(Path, arc, layerIndex);
}

public sealed partial class Stage
{
    internal EditTarget ArcEditTarget(string path, CompositionArc arc, int layerIndex)
    {
        var occurrence = arc.Layers[layerIndex];
        using var prim = new PinnedUtf8(path);
        using var kind = new PinnedUtf8(arc.Kind);
        using var site = new PinnedUtf8(arc.Site);
        var key = new NativeArcTarget(kind.View, site.View, occurrence.Layer.Id, occurrence.Offset, occurrence.Scale);
        Native.Check(Native.ArcEditTarget(handle, prim.View, key, out var pointer, out var error), error);
        return new(this, pointer);
    }

    /// <summary>Select a direct variant site such as /Asset{style=plain} in a local layer, in layer time.</summary>
    public EditTarget GetVariantEditTarget(string site, Layer? layer = null)
    {
        using var root = layer == null ? RootLayer() : null;
        using var name = new PinnedUtf8(site);
        Native.Check(Native.VariantEditTarget(handle, (layer ?? root!).Handle, name.View,
            out var pointer, out var error), error);
        return new(this, pointer);
    }

    internal string? MapToSpecPath(EditTarget target, string path)
    {
        using var name = new PinnedUtf8(path);
        Native.Check(Native.MapToSpecPath(handle, target.Handle, name.View, out var pointer, out var error), error);
        using var bytes = new NativeHandle(pointer, Native.BytesFree);
        var result = Native.BytesView(bytes);
        return result.Length == 0 ? null : result.Decode();
    }

    internal EditReceipt Commit(NativeHandle batch, EditTarget target)
    {
        Native.Check(Native.ApplyTarget(handle, target.Handle, batch, out var pointer, out var error), error);
        return new(pointer);
    }
}

[StructLayout(LayoutKind.Sequential)]
internal readonly record struct NativeArcTarget(NativeString Kind, NativeString Site, ulong Layer, double Offset, double Scale);

internal static partial class Native
{
    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_stage_arc_edit_target")]
    internal static partial uint ArcEditTarget(NativeHandle stage, NativeString prim, NativeArcTarget arc,
        out nint result, out nint error);

    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_stage_variant_edit_target")]
    internal static partial uint VariantEditTarget(NativeHandle stage, NativeHandle layer, NativeString site,
        out nint result, out nint error);

    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_edit_target_layer")]
    internal static partial uint EditTargetLayer(NativeHandle target, out nint result, out nint error);

    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_stage_map_to_spec_path")]
    internal static partial uint MapToSpecPath(NativeHandle stage, NativeHandle target, NativeString path,
        out nint result, out nint error);

    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_stage_apply_target")]
    internal static partial uint ApplyTarget(NativeHandle stage, NativeHandle target, NativeHandle batch,
        out nint receipt, out nint error);

    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_edit_target_free")]
    internal static partial void EditTargetFree(nint target);
}
