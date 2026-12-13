// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

using System.Runtime.CompilerServices;
using System.Runtime.InteropServices;

namespace Layerstack;

/// <summary>One visit to an authored spec. Stage time equals layer time times Scale plus Offset.
/// LayerId belongs to the source document. Only explanations include a Role
/// (contributed, block or ignored) and optional Detail (contribution or cause).</summary>
public sealed record Opinion(ulong LayerId, string? Identifier, string SpecPath, string? Arc,
    double Offset, double Scale, string? Role, string? Detail);

/// <summary>Resolution summary, stage-time sample bracket and consulted opinions, strongest first.</summary>
public sealed record ValueExplanation(ValueSource Source, (double Lower, double Upper)? Samples, Opinion[] Opinions);

public sealed partial class Prim
{
    /// <summary>Return all contributing prim spec occurrences, strongest first.</summary>
    public Opinion[] GetPrimStack() => Stage.SpecStack(Path);
}

public sealed partial class Stage
{
    internal Opinion[] SpecStack(string path)
    {
        using var name = new PinnedUtf8(path);
        Native.Check(Native.SpecStack(handle, name.View, out var pointer, out var error), error);
        using var owner = new NativeHandle(pointer, Native.OpinionsFree);
        return CopyOpinions(owner);
    }

    internal ValueExplanation ExplainAttribute(string path, double? time)
    {
        using var name = new PinnedUtf8(path);
        Native.Check(Native.ExplainAttribute(handle, name.View, NativeTime.From(time),
            out var pointer, out var error), error);
        using var owner = new NativeHandle(pointer, Native.OpinionsFree);
        Native.Check(Native.OpinionsResolution(owner, out var view));
        var source = view.Source;
        var summary = new ValueSource((ValueSourceKind)source.Kind, source.HasValue != 0, source.SeededByFallback != 0);
        return new(summary, summary.Kind == ValueSourceKind.Samples ? (view.Lower, view.Upper) : null, CopyOpinions(owner));
    }

    private static Opinion[] CopyOpinions(NativeHandle owner)
    {
        static string? Optional(NativeString s) => s.Length == 0 ? null : s.Decode();
        var result = new Opinion[checked((int)Native.OpinionsCount(owner))];
        for (int i = 0; i < result.Length; i++)
        {
            Native.Check(Native.OpinionsGet(owner, (nuint)i, out var row));
            result[i] = new(row.Layer, Optional(row.Identifier), row.Path.Decode(), Optional(row.Arc),
                row.Offset, row.Scale, Optional(row.Role), Optional(row.Detail));
        }
        return result;
    }
}

[StructLayout(LayoutKind.Sequential)]
internal readonly record struct NativeOpinion(ulong Layer, NativeString Identifier, NativeString Path,
    NativeString Arc, NativeString Role, NativeString Detail, double Offset, double Scale);

[StructLayout(LayoutKind.Sequential)]
internal readonly record struct NativeResolution(NativeSource Source, double Lower, double Upper);

internal static partial class Native
{
    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_stage_spec_stack")]
    internal static partial uint SpecStack(NativeHandle stage, NativeString path, out nint result, out nint error);

    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_stage_explain_attribute")]
    internal static partial uint ExplainAttribute(NativeHandle stage, NativeString path, NativeTime time,
        out nint result, out nint error);

    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_opinions_count")]
    internal static partial nuint OpinionsCount(NativeHandle owner);

    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_opinions_get")]
    internal static partial uint OpinionsGet(NativeHandle owner, nuint index, out NativeOpinion row);

    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_opinions_resolution")]
    internal static partial uint OpinionsResolution(NativeHandle owner, out NativeResolution view);

    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_opinions_free")]
    internal static partial void OpinionsFree(nint owner);
}
