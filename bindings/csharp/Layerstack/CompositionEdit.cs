// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

using System.Runtime.CompilerServices;
using System.Runtime.InteropServices;

namespace Layerstack;

[StructLayout(LayoutKind.Sequential)]
internal readonly record struct NativeArcEdit(NativeString Asset, NativeString Source,
    double Offset, double Scale, uint Payload, uint Action);

internal static partial class Native
{
    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_stage_set_payload_loaded")]
    internal static partial uint SetPayloadLoaded(NativeHandle stage, NativeString path, uint mode, out nint report, out nint error);
    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_edit_arc")]
    internal static partial uint EditArc(NativeHandle batch, NativeString path, NativeArcEdit arc, out nint error);
    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_edit_clear_arcs")]
    internal static partial uint ClearArcs(NativeHandle batch, NativeString path, uint payload, out nint error);
    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_edit_set_active")]
    internal static partial uint SetActive(NativeHandle batch, NativeString path, uint value, out nint error);
    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_edit_set_instanceable")]
    internal static partial uint SetInstanceable(NativeHandle batch, NativeString path, uint value, out nint error);
    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_edit_add_variant")]
    internal static partial uint AddVariant(NativeHandle batch, NativeString path, NativeString set, NativeString variant, out nint error);
    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_edit_remove_api")]
    internal static partial uint RemoveApi(NativeHandle batch, NativeString path, NativeString name, out nint error);
    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_edit_create_relationship")]
    internal static partial uint CreateRelationship(NativeHandle batch, NativeString path, uint custom, out nint error);
}

public sealed partial class Stage
{
    /// <summary>Load payloads or unload the subtree. Affects stage state only.</summary>
    public LoadReport SetPayloadLoaded(string path, bool loaded, bool descendants = true)
    {
        using var text = new PinnedUtf8(path);
        uint mode = loaded ? (descendants ? 1u : 2u) : 0u;
        Native.Check(Native.SetPayloadLoaded(handle, text.View, mode, out var pointer, out var error), error);
        return ReadReport(pointer);
    }
}

public sealed partial class PrimEdit
{
    private void Arc(uint payload, string asset, string target, double offset, double scale, ListPosition? position)
        => session.AppendScene(batch =>
    {
        using var path = new PinnedUtf8(Path);
        using var name = new PinnedUtf8(asset);
        using var source = new PinnedUtf8(target);
        if (position.HasValue && !Enum.IsDefined(position.Value))
            throw new ArgumentOutOfRangeException(nameof(position));
        var arc = new NativeArcEdit(name.View, source.View, offset, scale, payload,
            position.HasValue ? (uint)position.Value : 4u);
        Native.Check(Native.EditArc(batch, path.View, arc, out var error), error);
    });

    /// <summary>Add a reference. Pass an empty asset for an internal arc.</summary>
    public void AddReference(string asset, string target = "", double offset = 0, double scale = 1,
        ListPosition position = ListPosition.BackOfPrepend) => Arc(0, asset, target, offset, scale, position);

    /// <summary>Remove the matching authored reference.</summary>
    public void RemoveReference(string asset, string target = "", double offset = 0, double scale = 1) =>
        Arc(0, asset, target, offset, scale, null);

    /// <summary>Clear the local reference list and reveal weaker opinions.</summary>
    public void ClearReferences() => session.AppendScene(batch =>
    {
        using var path = new PinnedUtf8(Path);
        Native.Check(Native.ClearArcs(batch, path.View, 0, out var error), error);
    });

    /// <summary>Add a payload. Pass an empty asset for an internal arc.</summary>
    public void AddPayload(string asset, string target = "", double offset = 0, double scale = 1,
        ListPosition position = ListPosition.BackOfPrepend) => Arc(1, asset, target, offset, scale, position);

    /// <summary>Remove the matching authored payload.</summary>
    public void RemovePayload(string asset, string target = "", double offset = 0, double scale = 1) =>
        Arc(1, asset, target, offset, scale, null);

    /// <summary>Clear the local payload list and reveal weaker opinions.</summary>
    public void ClearPayloads() => session.AppendScene(batch =>
    {
        using var path = new PinnedUtf8(Path);
        Native.Check(Native.ClearArcs(batch, path.View, 1, out var error), error);
    });

    /// <summary>Author the active flag. Null removes the local opinion.</summary>
    public void SetActive(bool? value) => session.AppendScene(batch =>
    {
        using var path = new PinnedUtf8(Path);
        Native.Check(Native.SetActive(batch, path.View, value switch { true => 1u, false => 0u, null => 2u }, out var error), error);
    });

    /// <summary>Author the instanceable flag. Null removes the local opinion.</summary>
    public void SetInstanceable(bool? value) => session.AppendScene(batch =>
    {
        using var path = new PinnedUtf8(Path);
        Native.Check(Native.SetInstanceable(batch, path.View, value switch { true => 1u, false => 0u, null => 2u }, out var error), error);
    });

    /// <summary>Declare an unselected variant.</summary>
    public void AddVariant(string set, string variant) => session.AppendScene(batch =>
    {
        using var path = new PinnedUtf8(Path);
        using var name = new PinnedUtf8(set);
        using var value = new PinnedUtf8(variant);
        Native.Check(Native.AddVariant(batch, path.View, name.View, value.View, out var error), error);
    });

    /// <summary>Remove the full applied schema name, including any instance suffix.</summary>
    public void RemoveApi(string name) => session.AppendScene(batch =>
    {
        using var path = new PinnedUtf8(Path);
        using var value = new PinnedUtf8(name);
        Native.Check(Native.RemoveApi(batch, path.View, value.View, out var error), error);
    });

    /// <summary>Declare a relationship without changing its target list.</summary>
    public void CreateRelationship(string name, bool custom = true) => session.AppendScene(batch =>
    {
        using var path = new PinnedUtf8($"{Path}.{name}");
        Native.Check(Native.CreateRelationship(batch, path.View, custom ? 1u : 0u, out var error), error);
    });
}
