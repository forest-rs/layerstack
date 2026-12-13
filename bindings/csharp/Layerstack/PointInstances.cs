// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

using System.Runtime.CompilerServices;
using System.Runtime.InteropServices;

namespace Layerstack;

/// <summary>Detached point instances in instancer space. Matrices has 16 row-major doubles per
/// instance. Indices addresses the source arrays before masking. PrototypeIndices addresses Prototypes.</summary>
public sealed record PointInstances(string[] Prototypes, double[] Matrices, long[] Ids,
    uint[] Indices, uint[] PrototypeIndices)
{
    /// <summary>Number of returned instances.</summary>
    public int Count => Ids.Length;
}

public sealed partial class Stage
{
    /// <summary>Sample instances. By default include prototype transforms and omit hidden IDs.
    /// The motion base time defaults to the requested time.</summary>
    public unsafe PointInstances GetPointInstances(string path, double? time = null, double? baseTime = null,
        bool includePrototypeTransform = true, bool applyMask = true)
    {
        using var name = new PinnedUtf8(path);
        uint flags = (includePrototypeTransform ? 0u : 1u) | (applyMask ? 0u : 2u);
        Native.Check(Native.PointInstances(handle, name.View, NativeTime.From(time),
            NativeTime.From(baseTime ?? time), flags, out var pointer, out var error), error);
        using var owner = new NativeHandle(pointer, Native.PointInstancesFree);
        Native.Check(Native.PointInstancesView(owner, out var view));
        using var paths = new NativeHandle(view.Prototypes, static _ => { });
        int count = checked((int)view.Count);
        return new(
            CopyList(paths, static (path, _) => path),
            new ReadOnlySpan<double>((void*)view.Matrices, checked(count * 16)).ToArray(),
            new ReadOnlySpan<long>((void*)view.Ids, count).ToArray(),
            new ReadOnlySpan<uint>((void*)view.Indices, count).ToArray(),
            new ReadOnlySpan<uint>((void*)view.PrototypeIndices, count).ToArray());
    }

    /// <summary>In source order, 1 for visible and 0 for hidden. Empty means all visible.</summary>
    public byte[] GetInstanceMask(string path, double? time = null)
    {
        using var name = new PinnedUtf8(path);
        Native.Check(Native.InstanceMask(handle, name.View, NativeTime.From(time),
            out var pointer, out var error), error);
        using var bytes = new NativeHandle(pointer, Native.BytesFree);
        return Native.BytesView(bytes).Bytes.ToArray();
    }
}

[StructLayout(LayoutKind.Sequential)]
internal readonly record struct NativePointInstancesView(nint Prototypes, nuint Count, nint Matrices,
    nint Ids, nint Indices, nint PrototypeIndices);

internal static partial class Native
{
    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_stage_point_instances")]
    internal static partial uint PointInstances(NativeHandle stage, NativeString path, NativeTime time,
        NativeTime baseTime, uint flags, out nint result, out nint error);

    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_point_instances_view")]
    internal static partial uint PointInstancesView(NativeHandle owner, out NativePointInstancesView view);

    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_point_instances_free")]
    internal static partial void PointInstancesFree(nint owner);

    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_stage_instance_mask")]
    internal static partial uint InstanceMask(NativeHandle stage, NativeString path, NativeTime time,
        out nint result, out nint error);
}
