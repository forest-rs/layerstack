// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

using System.Runtime.CompilerServices;
using System.Runtime.InteropServices;

namespace Layerstack;

/// <summary>One anchored demand. Pending assets include the identifier to supply.</summary>
public sealed record ClipDemand(string AssetPath, string Owner, string SetName, string Role,
    string Status, string? Reason, string? Identifier, ulong Anchor);

/// <summary>A clip set configuration problem.</summary>
public sealed record ClipIssue(string Owner, string SetName, string Code);

/// <summary>Snapshot of bounded load work. A complete query may still describe a gap.</summary>
public sealed record ClipPreparation(bool Complete, bool BudgetExhausted, nuint LoadAttempts, string? Error,
    ClipDemand[] Demands, ClipDemand[] Unavailable, AssetFailure[] Failures, ClipIssue[] Issues);

[StructLayout(LayoutKind.Sequential)]
internal readonly record struct NativeClips(NativeString Error, nuint Attempts, nuint Demands, nuint Unavailable,
    nuint Failures, nuint Issues, uint Complete, uint Exhausted);

[StructLayout(LayoutKind.Sequential)]
internal readonly record struct NativeClipDemand(NativeString Asset, NativeString Owner, NativeString SetName,
    NativeString Role, NativeString Status, NativeString Reason, NativeString Identifier, ulong Anchor);

[StructLayout(LayoutKind.Sequential)]
internal readonly record struct NativeClipIssue(NativeString Owner, NativeString SetName, NativeString Code);

internal static partial class Native
{
    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_stage_prepare_clip_query")]
    internal static partial uint PrepareClipQuery(NativeHandle stage, NativeString path, NativeTime time, nuint loads, nuint demands, out nint report, out nint error);
    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_clips_view")]
    internal static partial uint ClipsView(NativeHandle report, out NativeClips view);
    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_clips_demand")]
    internal static partial uint ClipsDemand(NativeHandle report, nuint index, out NativeClipDemand value);
    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_clips_unavailable")]
    internal static partial uint ClipsUnavailable(NativeHandle report, nuint index, out NativeClipDemand value);
    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_clips_issue")]
    internal static partial uint ClipsIssue(NativeHandle report, nuint index, out NativeClipIssue value);
    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_clips_failure")]
    internal static partial uint ClipsFailure(NativeHandle report, nuint index, out NativeAssetFailure value);
    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_clips_free")]
    internal static partial void ClipsFree(nint owner);
}

public sealed partial class Stage
{
    internal ClipPreparation PrepareClipQuery(string path, double? time, nuint maxLoads, nuint maxDemands)
    {
        using var name = new PinnedUtf8(path);
        Native.Check(Native.PrepareClipQuery(handle, name.View, NativeTime.From(time), maxLoads, maxDemands,
            out var pointer, out var error), error);
        using var owner = new NativeHandle(pointer, Native.ClipsFree);
        Native.Check(Native.ClipsView(owner, out var view));

        ClipDemand[] Demands(nuint count, bool pending)
        {
            var rows = new ClipDemand[checked((int)count)];
            for (int i = 0; i < rows.Length; i++)
            {
                NativeClipDemand d;
                Native.Check(pending ? Native.ClipsUnavailable(owner, (nuint)i, out d)
                                     : Native.ClipsDemand(owner, (nuint)i, out d));
                rows[i] = new(d.Asset.Decode(), d.Owner.Decode(), d.SetName.Decode(), d.Role.Decode(),
                    d.Status.Decode(), OptionalIdentifier(d.Reason), OptionalIdentifier(d.Identifier), d.Anchor);
            }
            return rows;
        }

        var issues = new ClipIssue[checked((int)view.Issues)];
        for (int i = 0; i < issues.Length; i++)
        {
            Native.Check(Native.ClipsIssue(owner, (nuint)i, out var issue));
            issues[i] = new(issue.Owner.Decode(), issue.SetName.Decode(), issue.Code.Decode());
        }
        var failures = new AssetFailure[checked((int)view.Failures)];
        for (int i = 0; i < failures.Length; i++)
        {
            Native.Check(Native.ClipsFailure(owner, (nuint)i, out var failure));
            failures[i] = CopyFailure(failure);
        }
        return new(view.Complete != 0, view.Exhausted != 0, view.Attempts, OptionalIdentifier(view.Error),
            Demands(view.Demands, false), Demands(view.Unavailable, true), failures, issues);
    }
}
