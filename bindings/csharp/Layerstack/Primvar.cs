// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

using System.Runtime.CompilerServices;
using System.Runtime.InteropServices;

namespace Layerstack;

/// <summary>Primvar metadata at lookup. Reads use the live declaring prim, which can
/// be an ancestor. Repeat the lookup after changing inheritance or interpolation.
/// UnauthoredValuesIndex defaults to -1. Flattening retains the placeholder value.</summary>
public sealed record Primvar(Prim Prim, string Name, string TypeName, string Interpolation,
    int ElementSize, int UnauthoredValuesIndex, bool Indexed, bool IdTarget, bool MightBeTimeVarying)
{
    /// <summary>Attribute holding the original, unexpanded values.</summary>
    public PrimAttribute Attribute => new(Prim.Stage, $"{Prim.Path}.primvars:{Name}");

    /// <summary>Copy the indices at time, or return null if none resolve.</summary>
    public int[]? GetIndices(double? time = null)
    {
        try
        {
            using var value = Prim.Stage.ReadNumeric(Attribute.Path + ":indices", time);
            return value.Layout.TypeName == "int[]" ? value.Copy<int>() : null;
        }
        catch (LayerstackException error) when (error.Code is "attribute.not_found" or "value.not_found")
        {
            return null;
        }
    }

    /// <summary>Expand numeric values in ElementSize groups. Dispose the owned result.</summary>
    public NumericValue ComputeFlattened(double? time = null) =>
        Prim.Stage.FlattenPrimvar(Prim.Path, Name, time);
}

public sealed partial class Prim
{
    /// <summary>List local declarations or effective primvars with inheritance.</summary>
    public Primvar[] GetPrimvars(bool inherited = false) => Stage.ReadPrimvars(Path, null, inherited);

    /// <summary>Look up a primvar with or without the primvars: prefix.</summary>
    public Primvar? GetPrimvar(string name, bool inherited = false)
    {
        ArgumentNullException.ThrowIfNull(name);
        return Stage.ReadPrimvars(Path, name, inherited).SingleOrDefault();
    }
}

public sealed partial class Stage
{
    internal Primvar[] ReadPrimvars(string path, string? name, bool inherited)
    {
        using var text = new PinnedUtf8(path);
        nint pointer, error;
        if (name is null)
            Native.Check(Native.Primvars(handle, text.View, inherited ? 1u : 0u, out pointer, out error), error);
        else
        {
            using var key = new PinnedUtf8(name);
            Native.Check(Native.FindPrimvar(handle, text.View, key.View, inherited ? 1u : 0u, out pointer, out error), error);
        }

        using var vars = new NativeHandle(pointer, Native.PrimvarsFree);
        var result = new Primvar[checked((int)Native.PrimvarsCount(vars))];
        for (int i = 0; i < result.Length; i++)
        {
            Native.Check(Native.PrimvarsGet(vars, (nuint)i, out var row));
            result[i] = new(new Prim(this, row.Prim.Decode()), row.Name.Decode(), row.TypeName.Decode(),
                row.Interpolation.Decode(), row.ElementSize, row.UnauthoredValuesIndex,
                row.Indexed != 0, row.IdTarget != 0, row.MightBeTimeVarying != 0);
        }
        return result;
    }

    internal NumericValue FlattenPrimvar(string path, string name, double? time)
    {
        using var text = new PinnedUtf8(path);
        using var key = new PinnedUtf8(name);
        Native.Check(Native.FlattenPrimvar(handle, text.View, key.View, NativeTime.From(time),
            out var pointer, out var error), error);
        return new NumericValue(pointer);
    }
}

[StructLayout(LayoutKind.Sequential)]
internal readonly record struct NativePrimvarView(NativeString Prim, NativeString Name, NativeString TypeName,
    NativeString Interpolation, int ElementSize, int UnauthoredValuesIndex, uint Indexed, uint IdTarget,
    uint MightBeTimeVarying);

internal static partial class Native
{
    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_stage_primvars")]
    internal static partial uint Primvars(NativeHandle stage, NativeString path, uint inherited,
        out nint vars, out nint error);

    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_stage_find_primvar")]
    internal static partial uint FindPrimvar(NativeHandle stage, NativeString path, NativeString name,
        uint inherited, out nint vars, out nint error);

    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_stage_flatten_primvar")]
    internal static partial uint FlattenPrimvar(NativeHandle stage, NativeString prim, NativeString name,
        NativeTime time, out nint value, out nint error);

    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_primvars_count")]
    internal static partial nuint PrimvarsCount(NativeHandle vars);

    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_primvars_get")]
    internal static partial uint PrimvarsGet(NativeHandle vars, nuint index, out NativePrimvarView view);

    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_primvars_free")]
    internal static partial void PrimvarsFree(nint vars);
}
