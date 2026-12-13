// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

using System.Runtime.CompilerServices;
using System.Runtime.InteropServices;

namespace Layerstack;

/// <summary>Playback settings. Start and End are in stage time codes.</summary>
public sealed record Timing(double Start, double End, double TimeCodesPerSecond, double FramesPerSecond, bool HasRange);

/// <summary>How the segment following a knot interpolates.</summary>
public enum KnotInterpolation : uint { Block, Held, Linear, Curve }

/// <summary>A knot in stage coordinates. Only dual-valued knots have a separate PreValue.</summary>
public sealed record Knot(double Time, double Value, double? PreValue, double PreWidth, double PostWidth,
    double PreSlope, double PostSlope, KnotInterpolation Interpolation);

[StructLayout(LayoutKind.Sequential)]
internal readonly record struct NativeTiming(double Start, double End, double Tcps, double Fps, uint HasRange);

[StructLayout(LayoutKind.Sequential)]
internal readonly record struct NativeKnot(double Time, double Value, double PreValue, double PreWidth, double PostWidth,
    double PreSlope, double PostSlope, uint Interpolation, uint Dual);

internal static partial class Native
{
    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_stage_timing")]
    internal static partial uint Timing(NativeHandle stage, out NativeTiming value, out nint error);
    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_edit_set_timing")]
    internal static partial uint SetTiming(NativeHandle batch, double start, double end, double tcps, double fps, out nint error);
    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_stage_spline")]
    internal static partial uint Spline(NativeHandle stage, NativeString path, out nint owner, out nint error);
    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_spline_count")]
    internal static partial nuint SplineCount(NativeHandle owner);
    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_spline_knot")]
    internal static partial uint SplineKnot(NativeHandle owner, nuint index, out NativeKnot knot);
    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_spline_evaluate")]
    internal static partial uint SplineEvaluate(NativeHandle owner, double time, uint flags, out double value, out uint present, out nint error);
    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_spline_free")]
    internal static partial void SplineFree(nint owner);
}

/// <summary>An independent stage-time spline snapshot. Dispose after use.</summary>
public sealed class Spline : IDisposable
{
    private readonly NativeHandle handle;

    internal Spline(nint pointer) => handle = new(pointer, Native.SplineFree);

    /// <summary>Copy authored knots, excluding loop repetitions.</summary>
    public Knot[] GetKnots()
    {
        var knots = new Knot[checked((int)Native.SplineCount(handle))];
        for (int i = 0; i < knots.Length; i++)
        {
            Native.Check(Native.SplineKnot(handle, (nuint)i, out var k));
            knots[i] = new(k.Time, k.Value, k.Dual == 0 ? null : k.PreValue, k.PreWidth,
                k.PostWidth, k.PreSlope, k.PostSlope, (KnotInterpolation)k.Interpolation);
        }
        return knots;
    }

    /// <summary>Evaluate the value or slope, optionally from the left. Blocked segments return null.</summary>
    public double? Evaluate(double time, bool before = false, bool derivative = false)
    {
        var flags = (before ? 1u : 0u) | (derivative ? 2u : 0u);
        Native.Check(Native.SplineEvaluate(handle, time, flags, out var value, out var present, out var error), error);
        return present == 0 ? null : value;
    }

    public void Dispose() => handle.Dispose();
}

public sealed partial class Stage
{
    /// <summary>Read the stage's playback settings including USD fallbacks.</summary>
    public Timing GetTiming()
    {
        Native.Check(Native.Timing(handle, out var t, out var error), error);
        return new(t.Start, t.End, t.Tcps, t.Fps, t.HasRange != 0);
    }

    internal Spline ReadSpline(string path)
    {
        using var text = new PinnedUtf8(path);
        Native.Check(Native.Spline(handle, text.View, out var owner, out var error), error);
        return new(owner);
    }
}

public sealed partial class EditSession
{
    /// <summary>Set the playback range and rates on the root layer.</summary>
    public void SetTiming(double start, double end, double timeCodesPerSecond, double framesPerSecond)
        => AppendScene(batch => Native.Check(Native.SetTiming(batch, start, end,
            timeCodesPerSecond, framesPerSecond, out var error), error));
}
