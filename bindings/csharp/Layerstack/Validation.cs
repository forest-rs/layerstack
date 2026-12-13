// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

using System.Runtime.CompilerServices;
using System.Runtime.InteropServices;

namespace Layerstack;

/// <summary>Composed prim or property and authored source, where known.</summary>
public sealed record ValidationSite(string? Path, LayerIdentity? Layer, string? Spec);

/// <summary>Scene finding, its locations and applicable fixer descriptions.</summary>
public sealed record ValidationProblem(string Rule, string Code, string Severity, string Message,
    ValidationSite Site, ValidationSite[] Related, double? Time, IReadOnlyDictionary<string, string> Fixers);

/// <summary>A check that could not finish, separate from scene findings.</summary>
public sealed record ValidationFailure(string Rule, string Code, string Message);

/// <summary>Observed counts for one validation run.</summary>
public sealed record ValidationWork(ulong Prims, ulong RuleInvocations, ulong CustomInvocations,
    ulong PropertySpecs, ulong TokenValues, ulong MeshTimeEvaluations, ulong SubsetFamilies, ulong Connections);

/// <summary>Detached result. Valid means all checks completed without error findings.</summary>
public sealed record ValidationReport(bool Valid, string[] Rules, ValidationProblem[] Problems,
    ValidationFailure[] Failures, ValidationWork Work);

public sealed partial class Stage
{
    /// <summary>List validator identifiers and descriptions without reading scene files.</summary>
    public IReadOnlyDictionary<string, string> GetValidators()
    {
        Native.Check(Native.Validators(handle, out var pointer, out var error), error);
        return CopyList(pointer, static (name, description) => (name, description))
            .ToDictionary(row => row.name, row => row.description);
    }

    /// <summary>Run named validators and keyword matches, all by default. Only stage runs
    /// gather package evidence, which can read files. A null sample denotes default time.</summary>
    public unsafe ValidationReport Validate(IReadOnlyList<string>? validators = null,
        IReadOnlyList<string>? keywords = null, string? prim = null, bool subtree = false,
        IReadOnlyList<double?>? times = null)
    {
        if (times?.Count == 0 || prim == "")
            throw new ArgumentException("Expected at least one time and a nonempty path when supplied");
        using var names = new PinnedStrings(validators);
        using var keys = new PinnedStrings(keywords);
        using var path = new PinnedUtf8(prim ?? "");
        var samples = times?.Select(NativeTime.From).ToArray() ?? [];
        nint pointer;
        fixed (NativeString* first = names.Views, key = keys.Views)
        fixed (NativeTime* sample = samples)
        {
            var options = new NativeValidationOptions((nint)first, (nuint)names.Views.Length,
                (nint)key, (nuint)keys.Views.Length, (nint)sample, (nuint)samples.Length,
                path.View, subtree ? 1u : 0u);
            Native.Check(Native.Validate(handle, options, out pointer, out var error), error);
        }
        using var owner = new NativeHandle(pointer, Native.ValidationFree);
        Native.Check(Native.ValidationView(owner, out var view));
        var problems = new ValidationProblem[checked((int)view.ProblemCount)];
        for (var i = 0; i < problems.Length; i++)
        {
            Native.Check(Native.ValidationProblem(owner, (nuint)i, out var row));
            var related = new ValidationSite[checked((int)row.RelatedCount)];
            for (var j = 0; j < related.Length; j++)
            {
                Native.Check(Native.ValidationRelated(owner, (nuint)i, (nuint)j, out var site));
                related[j] = CopySite(site);
            }
            var fixers = BorrowedList(row.Fixers, static (name, description) => (name, description))
                .ToDictionary(f => f.name, f => f.description);
            problems[i] = new(row.Rule.Decode(), row.Code.Decode(), row.Severity.Decode(), row.Message.Decode(),
                CopySite(row.Site), related, row.Time.Kind == 0 ? null : row.Time.Value, fixers);
        }
        var failures = new ValidationFailure[checked((int)view.FailureCount)];
        for (var i = 0; i < failures.Length; i++)
        {
            Native.Check(Native.ValidationFailure(owner, (nuint)i, out var row));
            failures[i] = new(row.Rule.Decode(), row.Code.Decode(), row.Message.Decode());
        }
        var work = new ValidationWork(view.Prims, view.RuleInvocations, view.CustomInvocations,
            view.PropertySpecs, view.TokenValues, view.MeshTimeEvaluations, view.SubsetFamilies, view.Connections);
        return new(view.Valid != 0, Paths(view.Rules), problems, failures, work);
    }

    private static ValidationSite CopySite(NativeValidationSite site) => new(
        site.Path.Length == 0 ? null : site.Path.Decode(), site.HasLayer == 0 ? null : site.Layer.Copy(),
        site.Spec.Length == 0 ? null : site.Spec.Decode());
}

[StructLayout(LayoutKind.Sequential)]
internal readonly record struct NativeValidationOptions(
    nint Names,
    nuint NameCount,
    nint Keywords,
    nuint KeywordCount,
    nint Times,
    nuint TimeCount,
    NativeString Prim,
    uint Subtree);

[StructLayout(LayoutKind.Sequential)]
internal readonly record struct NativeValidationSite(
    NativeString Path,
    NativeIdentity Layer,
    NativeString Spec,
    uint HasLayer);

[StructLayout(LayoutKind.Sequential)]
internal readonly record struct NativeValidationView(
    nint Rules,
    nuint ProblemCount,
    nuint FailureCount,
    uint Valid,
    nuint Prims,
    nuint RuleInvocations,
    nuint CustomInvocations,
    nuint PropertySpecs,
    nuint TokenValues,
    nuint MeshTimeEvaluations,
    nuint SubsetFamilies,
    nuint Connections);

[StructLayout(LayoutKind.Sequential)]
internal readonly record struct NativeValidationProblem(
    NativeString Rule,
    NativeString Code,
    NativeString Severity,
    NativeString Message,
    NativeValidationSite Site,
    nuint RelatedCount,
    NativeTime Time,
    nint Fixers);

[StructLayout(LayoutKind.Sequential)]
internal readonly record struct NativeValidationFailure(
    NativeString Rule,
    NativeString Code,
    NativeString Message);

internal static partial class Native
{
    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_stage_validators")]
    internal static partial uint Validators(NativeHandle stage, out nint list, out nint error);

    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_stage_validate")]
    internal static partial uint Validate(NativeHandle stage, NativeValidationOptions options, out nint result, out nint error);

    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_validation_view")]
    internal static partial uint ValidationView(NativeHandle owner, out NativeValidationView view);

    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_validation_problem")]
    internal static partial uint ValidationProblem(NativeHandle owner, nuint index, out NativeValidationProblem problem);

    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_validation_related")]
    internal static partial uint ValidationRelated(NativeHandle owner, nuint index, nuint related, out NativeValidationSite site);

    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_validation_failure")]
    internal static partial uint ValidationFailure(NativeHandle owner, nuint index, out NativeValidationFailure failure);

    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_validation_free")]
    internal static partial void ValidationFree(nint owner);
}
