// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

using System.Runtime.CompilerServices;
using System.Runtime.InteropServices;

namespace Layerstack;

/// <summary>A dependency that was missing or rejected, with its authored and storage identities.</summary>
public sealed record AssetFailure(string AssetPath, ulong? Anchor, string Code, string Message, string? Identifier);

/// <summary>Work spent reading a layer. Times are milliseconds on the host clock, or null without a clock.</summary>
public sealed record LayerRead(ulong Layer, string? Identifier, ulong Bytes, ulong Prims,
    double? StartMs, double? EndMs, double? OwnMs);

/// <summary>Work spent composing a batch. Times are milliseconds on the host clock, or null without a clock.</summary>
public sealed record Composition(ulong Layers, double? StartMs, double? EndMs);

/// <summary>Import evidence with source/member identity and the formatted diagnostic's original span/path.</summary>
public sealed record ImportDiagnostic(string? Identifier, string Member, string Message, bool IsError);

/// <summary>Evidence from one load call, copied into managed memory. Layer IDs belong to the originating stage.</summary>
public sealed record LoadReport(ulong[] Loaded, AssetFailure[] Failures, LayerRead[] Reads,
    Composition[] Compositions, ImportDiagnostic[] Diagnostics)
{
    /// <summary>Whether any asset failed or any diagnostic is an error.</summary>
    public bool HasErrors => Failures.Length != 0 || Diagnostics.Any(diagnostic => diagnostic.IsError);
}

[StructLayout(LayoutKind.Sequential)]
internal readonly record struct NativeLoadReportView(
    nuint LoadedCount, nuint FailureCount, nuint ReadCount, nuint CompositionCount, nuint DiagnosticCount, uint HasErrors);

[StructLayout(LayoutKind.Sequential)]
internal readonly record struct NativeAssetFailure(
    NativeString AssetPath, NativeString Code, NativeString Message, NativeString Identifier, ulong Anchor, uint HasAnchor);

[StructLayout(LayoutKind.Sequential)]
internal readonly record struct NativeLayerRead(
    ulong Layer, NativeString Identifier, ulong Bytes, ulong Prims, double StartMs, double EndMs, double OwnMs, uint HasTime);

[StructLayout(LayoutKind.Sequential)]
internal readonly record struct NativeComposition(ulong Layers, double StartMs, double EndMs, uint HasTime);

[StructLayout(LayoutKind.Sequential)]
internal readonly record struct NativeImportDiagnostic(
    NativeString Identifier, NativeString Member, NativeString Message, uint IsError);

internal static partial class Native
{
    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_stage_load_supplied_report")]
    internal static partial uint LoadSuppliedReport(NativeHandle stage, out nint report, out nint error);
    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_load_report_view")]
    internal static partial uint LoadReportView(NativeHandle report, out NativeLoadReportView view);
    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_load_report_loaded")]
    internal static partial uint LoadReportLoaded(NativeHandle report, nuint index, out ulong layer);
    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_load_report_failure")]
    internal static partial uint LoadReportFailure(NativeHandle report, nuint index, out NativeAssetFailure failure);
    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_load_report_read")]
    internal static partial uint LoadReportRead(NativeHandle report, nuint index, out NativeLayerRead read);
    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_load_report_composition")]
    internal static partial uint LoadReportComposition(NativeHandle report, nuint index, out NativeComposition composition);
    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_load_report_diagnostic")]
    internal static partial uint LoadReportDiagnostic(NativeHandle report, nuint index, out NativeImportDiagnostic diagnostic);
    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_load_report_free")]
    internal static partial void LoadReportFree(nint report);
}

public sealed partial class Stage
{
    /// <summary>Loads supplied dependencies and composes accepted layers. Inspect the returned report for
    /// individual missing or rejected assets. Unanswered assets stay pending. Caller and operation-level
    /// failures throw LayerstackException. The report remains valid after another load or stage disposal.</summary>
    public LoadReport LoadSupplied()
    {
        Native.Check(Native.LoadSuppliedReport(handle, out var pointer, out var error), error);
        using var report = new NativeHandle(pointer, Native.LoadReportFree);
        Native.Check(Native.LoadReportView(report, out var view));
        var loaded = new ulong[checked((int)view.LoadedCount)];
        for (var i = 0; i < loaded.Length; i++)
            Native.Check(Native.LoadReportLoaded(report, checked((nuint)i), out loaded[i]));
        var failures = new AssetFailure[checked((int)view.FailureCount)];
        for (var i = 0; i < failures.Length; i++)
        {
            Native.Check(Native.LoadReportFailure(report, checked((nuint)i), out var failure));
            failures[i] = new(failure.AssetPath.Decode(), failure.HasAnchor != 0 ? failure.Anchor : null,
                failure.Code.Decode(), failure.Message.Decode(), OptionalIdentifier(failure.Identifier));
        }
        var reads = new LayerRead[checked((int)view.ReadCount)];
        for (var i = 0; i < reads.Length; i++)
        {
            Native.Check(Native.LoadReportRead(report, checked((nuint)i), out var read));
            reads[i] = new(read.Layer, OptionalIdentifier(read.Identifier), read.Bytes, read.Prims,
                read.HasTime != 0 ? read.StartMs : null, read.HasTime != 0 ? read.EndMs : null,
                read.HasTime != 0 ? read.OwnMs : null);
        }
        var compositions = new Composition[checked((int)view.CompositionCount)];
        for (var i = 0; i < compositions.Length; i++)
        {
            Native.Check(Native.LoadReportComposition(report, checked((nuint)i), out var composition));
            compositions[i] = new(composition.Layers,
                composition.HasTime != 0 ? composition.StartMs : null,
                composition.HasTime != 0 ? composition.EndMs : null);
        }
        var diagnostics = new ImportDiagnostic[checked((int)view.DiagnosticCount)];
        for (var i = 0; i < diagnostics.Length; i++)
        {
            Native.Check(Native.LoadReportDiagnostic(report, checked((nuint)i), out var diagnostic));
            diagnostics[i] = new(OptionalIdentifier(diagnostic.Identifier), diagnostic.Member.Decode(),
                diagnostic.Message.Decode(), diagnostic.IsError != 0);
        }
        return new(loaded, failures, reads, compositions, diagnostics);
    }

    private static string? OptionalIdentifier(NativeString text) => text.Data == 0 ? null : text.Decode();
}
