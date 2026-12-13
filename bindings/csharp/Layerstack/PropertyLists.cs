// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

using System.Runtime.CompilerServices;
using System.Runtime.InteropServices;

namespace Layerstack;

/// <summary>Position in an authored prepend or append list.</summary>
public enum ListPosition : uint
{
    /// <summary>After the existing prepended paths (the USD default).</summary>
    BackOfPrepend = 0,
    /// <summary>Before the existing prepended paths.</summary>
    FrontOfPrepend = 1,
    /// <summary>Before the existing appended paths.</summary>
    FrontOfAppend = 2,
    /// <summary>After the existing appended paths.</summary>
    BackOfAppend = 3,
}

public sealed partial class PrimEdit
{
    /// <summary>Add a target at the chosen list position.</summary>
    public void AddTarget(string name, string target, ListPosition position = ListPosition.BackOfPrepend) => session.AppendScene(batch =>
    {
        using var path = new PinnedUtf8($"{Path}.{name}");
        using var item = new PinnedUtf8(target);
        Native.Check(Native.AddTarget(batch, path.View, item.View, (uint)position, out var error), error);
    });

    /// <summary>Remove a target, including one authored by a weaker layer.</summary>
    public void RemoveTarget(string name, string target) => session.AppendScene(batch =>
    {
        using var path = new PinnedUtf8($"{Path}.{name}");
        using var item = new PinnedUtf8(target);
        Native.Check(Native.RemoveTarget(batch, path.View, item.View, out var error), error);
    });

    /// <summary>Clear the local target list to reveal weaker opinions.</summary>
    public void ClearTargets(string name) => session.AppendScene(batch =>
    {
        using var path = new PinnedUtf8($"{Path}.{name}");
        Native.Check(Native.ClearTargets(batch, path.View, out var error), error);
    });

    /// <summary>Replace all connections. An explicit empty list hides weaker opinions.</summary>
    public unsafe void SetConnections(string name, params string[] sources) => session.AppendScene(batch =>
    {
        using var path = new PinnedUtf8($"{Path}.{name}");
        ArgumentNullException.ThrowIfNull(sources);
        using var items = new PinnedStrings(sources);
        fixed (NativeString* first = items.Views)
            Native.Check(Native.SetConnections(batch, path.View, first, (nuint)items.Views.Length, out var error), error);
    });

    /// <summary>Add a connection at the chosen list position.</summary>
    public void AddConnection(string name, string source, ListPosition position = ListPosition.BackOfPrepend) => session.AppendScene(batch =>
    {
        using var path = new PinnedUtf8($"{Path}.{name}");
        using var item = new PinnedUtf8(source);
        Native.Check(Native.AddConnection(batch, path.View, item.View, (uint)position, out var error), error);
    });

    /// <summary>Remove a connection, including one authored by a weaker layer.</summary>
    public void RemoveConnection(string name, string source) => session.AppendScene(batch =>
    {
        using var path = new PinnedUtf8($"{Path}.{name}");
        using var item = new PinnedUtf8(source);
        Native.Check(Native.RemoveConnection(batch, path.View, item.View, out var error), error);
    });

    /// <summary>Clear the local connection list to reveal weaker opinions.</summary>
    public void ClearConnections(string name) => session.AppendScene(batch =>
    {
        using var path = new PinnedUtf8($"{Path}.{name}");
        Native.Check(Native.ClearConnections(batch, path.View, out var error), error);
    });
}

internal static partial class Native
{
    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_edit_add_target")]
    internal static partial uint AddTarget(NativeHandle batch, NativeString path,
        NativeString item, uint position, out nint error);

    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_edit_remove_target")]
    internal static partial uint RemoveTarget(NativeHandle batch, NativeString path,
        NativeString item, out nint error);

    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_edit_clear_targets")]
    internal static partial uint ClearTargets(NativeHandle batch, NativeString path,
        out nint error);

    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_edit_set_connections")]
    internal static unsafe partial uint SetConnections(NativeHandle batch, NativeString path,
        NativeString* sources, nuint count, out nint error);

    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_edit_add_connection")]
    internal static partial uint AddConnection(NativeHandle batch, NativeString path,
        NativeString item, uint position, out nint error);

    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_edit_remove_connection")]
    internal static partial uint RemoveConnection(NativeHandle batch, NativeString path,
        NativeString item, out nint error);

    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_edit_clear_connections")]
    internal static partial uint ClearConnections(NativeHandle batch, NativeString path,
        out nint error);
}
