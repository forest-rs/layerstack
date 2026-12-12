// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

using System.Runtime.CompilerServices;
using System.Runtime.InteropServices;
using System.Text;

namespace Layerstack;

internal sealed class NativeHandle : SafeHandle
{
    private readonly Action<nint> release;

    internal NativeHandle(nint pointer, Action<nint> release) : base(0, ownsHandle: true)
    {
        this.release = release;
        SetHandle(pointer);
    }

    public override bool IsInvalid => handle == 0;

    protected override bool ReleaseHandle()
    {
        release(handle);
        return true;
    }
}

internal sealed class PinnedUtf8 : IDisposable
{
    private GCHandle pin;

    internal PinnedUtf8(string text)
    {
        var bytes = Encoding.UTF8.GetBytes(text);
        pin = GCHandle.Alloc(bytes, GCHandleType.Pinned);
        View = new NativeString(pin.AddrOfPinnedObject(), checked((nuint)bytes.Length));
    }

    internal NativeString View { get; }
    public void Dispose() => pin.Free();
}

internal sealed class PinnedStrings : IDisposable
{
    private readonly PinnedUtf8[] owners;
    internal NativeString[] Views { get; }

    internal PinnedStrings(IReadOnlyList<string>? strings)
    {
        Views = new NativeString[strings?.Count ?? 0];
        owners = new PinnedUtf8[Views.Length];
        try
        {
            for (int i = 0; i < Views.Length; i++)
            {
                owners[i] = new PinnedUtf8(strings![i]);
                Views[i] = owners[i].View;
            }
        }
        catch
        {
            Dispose();
            throw;
        }
    }

    public void Dispose()
    {
        foreach (var owner in owners) owner?.Dispose();
    }
}

[StructLayout(LayoutKind.Sequential)]
internal readonly record struct NativeString(nint Data, nuint Length)
{
    internal unsafe ReadOnlySpan<byte> Bytes => new((void*)Data, checked((int)Length));
    internal string Decode() => Encoding.UTF8.GetString(Bytes);
}

[StructLayout(LayoutKind.Sequential)]
internal readonly record struct NativeTime(double Value, uint Kind)
{
    internal static NativeTime From(double? value) =>
        value is double time ? new(time, 1) : default;
}

[StructLayout(LayoutKind.Sequential)]
internal readonly record struct NativeScalar(
    uint Kind, long Signed, ulong Unsigned, double Real, NativeString Text)
{
    internal Scalar Decode() => Kind switch
    {
        1 => new Scalar.Boolean(Unsigned != 0),
        2 => new Scalar.Signed(Signed),
        3 => new Scalar.Unsigned(Unsigned),
        4 => new Scalar.Real(Real),
        5 => new Scalar.String(Text.Decode()),
        6 => new Scalar.Token(Text.Decode()),
        7 => new Scalar.Asset(Text.Decode()),
        _ => throw new InvalidDataException($"Unknown Layerstack scalar kind {Kind}."),
    };
}

[StructLayout(LayoutKind.Sequential)]
internal readonly record struct NativeListEntry(NativeString Name, NativeString Detail);

[StructLayout(LayoutKind.Sequential)]
internal readonly record struct NativeMeshChannels(nint VertexPoints, nint Colors, nuint UvSetCount, nuint RangeCount);

[StructLayout(LayoutKind.Sequential)]
internal readonly record struct NativeMeshUvSet(NativeString Name, nint Values);

[StructLayout(LayoutKind.Sequential)]
internal readonly record struct NativeMeshRange(NativeString SubsetPath, uint First, uint Count);

[StructLayout(LayoutKind.Sequential)]
internal readonly record struct NativeMeshView(
    nint Positions, nint Normals, nint St, nuint VertexCount,
    nint Indices, nuint IndexCount, nint TriangleFaces)
{
    internal unsafe MeshBuffers Copy(NativeHandle mesh)
    {
        var vertices = checked((int)VertexCount);
        var indices = checked((int)IndexCount);
        Native.Check(Native.MeshChannels(mesh, out var channels));
        var sets = new Dictionary<string, float[]>(checked((int)channels.UvSetCount), StringComparer.Ordinal);
        for (nuint i = 0; i < channels.UvSetCount; i++)
        {
            Native.Check(Native.MeshUvSet(mesh, i, out var uv));
            sets.Add(uv.Name.Decode(), new ReadOnlySpan<float>((void*)uv.Values, checked(vertices * 2)).ToArray());
        }
        var ranges = new DrawRange[checked((int)channels.RangeCount)];
        for (int i = 0; i < ranges.Length; i++)
        {
            Native.Check(Native.MeshRange(mesh, (nuint)i, out var range));
            ranges[i] = new(range.SubsetPath.Length == 0 ? null : range.SubsetPath.Decode(),
                checked((int)range.First), checked((int)range.Count));
        }
        return new(
            new ReadOnlySpan<float>((void*)Positions, checked(vertices * 3)).ToArray(),
            new ReadOnlySpan<float>((void*)Normals, checked(vertices * 3)).ToArray(),
            St == 0 ? null : new ReadOnlySpan<float>((void*)St, checked(vertices * 2)).ToArray(),
            new ReadOnlySpan<uint>((void*)Indices, indices).ToArray(),
            new ReadOnlySpan<uint>((void*)TriangleFaces, indices / 3).ToArray(),
            new ReadOnlySpan<uint>((void*)channels.VertexPoints, vertices).ToArray(),
            channels.Colors == 0 ? null : new ReadOnlySpan<float>((void*)channels.Colors, checked(vertices * 3)).ToArray(),
            sets, ranges
        );
    }
}

internal static partial class Native
{
    private const string Library = "layerstack_ffi";

    static Native()
    {
        NativeLibrary.SetDllImportResolver(typeof(Native).Assembly, (name, _, _) =>
        {
            if (name == Library &&
                Environment.GetEnvironmentVariable("LAYERSTACK_NATIVE_LIBRARY") is { Length: > 0 } path)
            {
                return NativeLibrary.Load(path);
            }
            return 0;
        });
    }

    internal static void Check(uint status, nint error = 0)
    {
        using var owner = new NativeHandle(error, ErrorFree);
        if (status == 0)
            return;

        var code = error == 0 ? "native.status" : ErrorCode(owner).Decode();
        var message = error == 0 ? $"Layerstack returned status {status}." : ErrorMessage(owner).Decode();
        // Both string views borrow from owner beyond the interop calls.
        GC.KeepAlive(owner);
        var index = error == 0 ? nuint.MaxValue : ErrorEditIndex(owner);
        throw new LayerstackException(status, code, message, index == nuint.MaxValue ? null : index);
    }

    internal static void RequireAbi()
    {
        var actual = AbiVersion();
        if (actual >> 16 != 1)
            throw new NotSupportedException($"Layerstack ABI 1.x is required. The loaded library reports 0x{actual:X}.");
    }

    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_abi_version")]
    internal static partial uint AbiVersion();

    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_stage_create")]
    internal static partial uint CreateStage(NativeString identifier, out nint stage, out nint error);

    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_stage_open_file")]
    internal static partial uint OpenFile(NativeString path, out nint stage, out nint error);

    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_stage_open_bytes")]
    internal static unsafe partial uint OpenBytes(NativeString identifier, byte* data, nuint length, out nint stage, out nint error);

    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_stage_root_layer")]
    internal static partial uint RootLayer(NativeHandle stage, out nint layer, out nint error);

    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_stage_local_layer")]
    internal static partial uint LocalLayer(NativeHandle stage, NativeString identifier, out nint layer, out nint error);

    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_stage_prims")]
    internal static partial uint Prims(NativeHandle stage, out nint list, out nint error);

    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_stage_pending_assets")]
    internal static partial uint PendingAssets(NativeHandle stage, out nint list, out nint error);

    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_stage_supply_asset")]
    internal static unsafe partial uint SupplyAsset(NativeHandle stage, NativeString identifier, byte* data, nuint length, uint present, out nint error);

    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_stage_read_scalar")]
    internal static partial uint ReadScalar(NativeHandle stage, NativeString path, NativeTime time, out nint value, out nint error);

    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_stage_export_layer")]
    internal static partial uint ExportLayer(NativeHandle stage, NativeHandle layer, uint format, out nint bytes, out nint error);

    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_stage_read_mesh")]
    internal static partial uint ReadMesh(NativeHandle stage, NativeString path, NativeTime time, out nint mesh, out nint error);

    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_list_count")]
    internal static partial nuint ListCount(NativeHandle list);

    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_list_get")]
    internal static partial uint ListGet(NativeHandle list, nuint index, out NativeListEntry entry);

    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_value_type")]
    internal static partial NativeString ValueType(NativeHandle value);

    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_value_get")]
    internal static partial uint ValueGet(NativeHandle value, out NativeScalar scalar);

    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_layer_identifier")]
    internal static partial NativeString LayerIdentifier(NativeHandle layer);

    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_bytes_view")]
    internal static partial NativeString BytesView(NativeHandle bytes);

    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_stage_read_mesh_with_uv_sets")]
    internal static unsafe partial uint ReadMeshWithUvSets(NativeHandle stage, NativeString path, NativeTime time,
        NativeString* names, nuint count, out nint mesh, out nint error);

    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_mesh_channels")]
    internal static partial uint MeshChannels(NativeHandle mesh, out NativeMeshChannels channels);

    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_mesh_uv_set")]
    internal static partial uint MeshUvSet(NativeHandle mesh, nuint index, out NativeMeshUvSet set);

    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_mesh_range")]
    internal static partial uint MeshRange(NativeHandle mesh, nuint index, out NativeMeshRange range);

    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_mesh_view")]
    internal static partial uint MeshView(NativeHandle mesh, out NativeMeshView view);

    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_error_code")]
    internal static partial NativeString ErrorCode(NativeHandle error);

    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_error_message")]
    internal static partial NativeString ErrorMessage(NativeHandle error);

    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_stage_free")]
    internal static partial void StageFree(nint handle);

    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_layer_free")]
    internal static partial void LayerFree(nint handle);

    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_list_free")]
    internal static partial void ListFree(nint handle);

    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_value_free")]
    internal static partial void ValueFree(nint handle);

    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_mesh_free")]
    internal static partial void MeshFree(nint handle);

    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_bytes_free")]
    internal static partial void BytesFree(nint handle);

    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_error_free")]
    internal static partial void ErrorFree(nint handle);
}
