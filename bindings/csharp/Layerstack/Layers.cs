// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

using System.Runtime.CompilerServices;
using System.Runtime.InteropServices;

namespace Layerstack;

/// <summary>Stage-local settings. Schemas map new typed names to their already registered bases.</summary>
public sealed record StageOptions(bool Session = false, bool LoadPayloads = true,
    IReadOnlyDictionary<string, string>? Schemas = null);

/// <summary>One authored sublayer. Parent time equals local time times Scale plus Offset.</summary>
public sealed record Sublayer(string Asset, double Offset = 0, double Scale = 1);

[StructLayout(LayoutKind.Sequential)]
internal readonly record struct NativeOptions(nint Schemas, nuint Count, uint Flags);

[StructLayout(LayoutKind.Sequential)]
internal readonly record struct NativeSublayer(NativeString Asset, double Offset, double Scale);

internal static partial class Native
{
    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_stage_open_with_options")]
    internal static unsafe partial uint OpenWithOptions(uint source, NativeString name, byte* data, nuint length, NativeOptions options, out nint stage, out nint error);
    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_stage_session_layer")]
    internal static partial uint SessionLayer(NativeHandle stage, out nint layer, out nint error);
    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_stage_set_muted")]
    internal static partial uint SetMuted(NativeHandle stage, NativeString name, uint muted, out nint report, out nint error);
    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_stage_muted_layers")]
    internal static partial uint MutedLayers(NativeHandle stage, out nint list, out nint error);
    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_stage_sublayers")]
    internal static partial uint Sublayers(NativeHandle stage, NativeHandle layer, out nint owner, out nint error);
    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_sublayers_count")]
    internal static partial nuint SublayersCount(NativeHandle owner);
    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_sublayers_get")]
    internal static partial uint SublayersGet(NativeHandle owner, nuint index, out NativeSublayer entry);
    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_sublayers_free")]
    internal static partial void SublayersFree(nint owner);
    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_edit_set_sublayers")]
    internal static unsafe partial uint SetSublayers(NativeHandle batch, NativeSublayer* entries, nuint count, out nint error);
}

public sealed partial class Stage
{
    /// <summary>Create an empty stage with stage-local settings.</summary>
    public static Stage Create(string identifier, StageOptions options) => OpenConfigured(0, identifier, [], options);

    /// <summary>Open a file with stage-local settings.</summary>
    public static Stage Open(string path, StageOptions options) => OpenConfigured(1, path, [], options);

    /// <summary>Open host-supplied bytes with stage-local settings.</summary>
    public static Stage OpenBytes(string identifier, ReadOnlySpan<byte> bytes, StageOptions options) =>
        OpenConfigured(2, identifier, bytes, options);

    private static unsafe Stage OpenConfigured(uint source, string name, ReadOnlySpan<byte> bytes, StageOptions options)
    {
        Native.RequireAbi();
        using var text = new PinnedUtf8(name);
        using var schemas = new PinnedStrings(options.Schemas?.SelectMany(p => new[] { p.Key, p.Value }).ToArray());
        fixed (byte* data = bytes)
        fixed (NativeString* pairs = schemas.Views)
        {
            var flags = (options.Session ? 1u : 0u) | (options.LoadPayloads ? 0u : 2u);
            var config = new NativeOptions((nint)pairs, (nuint)(schemas.Views.Length / 2), flags);
            Native.Check(Native.OpenWithOptions(source, text.View, data, (nuint)bytes.Length, config,
                out var pointer, out var error), error);
            return new(pointer);
        }
    }

    /// <summary>Select the anonymous session requested at open. Dispose the selection.</summary>
    public Layer SessionLayer()
    {
        Native.Check(Native.SessionLayer(handle, out var pointer, out var error), error);
        return new(pointer);
    }

    /// <summary>Return the current muted identifiers.</summary>
    public string[] MutedLayers()
    {
        Native.Check(Native.MutedLayers(handle, out var pointer, out var error), error);
        return CopyList(pointer, static (name, _) => name);
    }

    /// <summary>Change stage muting and read any newly requested assets.</summary>
    public LoadReport SetMuted(string identifier, bool muted)
    {
        using var name = new PinnedUtf8(identifier);
        Native.Check(Native.SetMuted(handle, name.View, muted ? 1u : 0u, out var pointer, out var error), error);
        return ReadReport(pointer);
    }

    /// <summary>Snapshot the layer's authored sublayers, strongest first.</summary>
    public Sublayer[] Sublayers(Layer layer)
    {
        Native.Check(Native.Sublayers(handle, layer.Handle, out var pointer, out var error), error);
        using var owner = new NativeHandle(pointer, Native.SublayersFree);
        var result = new Sublayer[checked((int)Native.SublayersCount(owner))];
        for (int i = 0; i < result.Length; i++)
        {
            Native.Check(Native.SublayersGet(owner, (nuint)i, out var row));
            result[i] = new(row.Asset.Decode(), row.Offset, row.Scale);
        }
        return result;
    }
}

public sealed partial class EditSession
{
    /// <summary>Replace all sublayers on the direct local edit target. Pass an empty list to clear.</summary>
    public unsafe void SetSublayers(params Sublayer[] entries) => AppendScene(batch =>
    {
        var snapshot = entries.ToArray();
        using var names = new PinnedStrings(snapshot.Select(e => e.Asset).ToArray());
        var rows = snapshot.Select((e, i) => new NativeSublayer(names.Views[i], e.Offset, e.Scale)).ToArray();
        fixed (NativeSublayer* data = rows)
            Native.Check(Native.SetSublayers(batch, data, (nuint)rows.Length, out var error), error);
    });
}
