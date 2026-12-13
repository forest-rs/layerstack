// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

using System.Runtime.CompilerServices;
using System.Runtime.InteropServices;

namespace Layerstack;

/// <summary>A recoverable connection problem and the affected USD path.</summary>
public sealed record ShadingIssue(string Kind, string At);

/// <summary>The chain from the requested property to a live producer.
/// Kind is shaderOutput for evaluation or authoredValue for reading.</summary>
public sealed record ShadingSource(PrimAttribute Attribute, string Kind, string[] Chain);

/// <summary>Successful branches and problems in connection order. Only material terminals
/// supply a shader and context. The universal context is empty. An absent context is null.</summary>
public sealed record ShadingTrace(ShadingSource[] Sources, ShadingIssue[] Issues, Prim? Shader, string? Context);

/// <summary>Port metadata and direct targets at inspection time, with a live attribute.</summary>
public sealed record ShaderPort(PrimAttribute Attribute, string Name, string? TypeName, bool Authored,
    IReadOnlyDictionary<string, string> SdrMetadata, string[] Connections, string[] InvalidConnections)
{
    /// <summary>Follow current connections through node graphs without executing shaders.</summary>
    public ShadingTrace GetValueSources() => Attribute.Stage.ValueSources(Attribute.Path);
}

/// <summary>Port tables keyed by name without the inputs: or outputs: prefix.</summary>
public sealed record Shading(IReadOnlyDictionary<string, ShaderPort> Inputs,
    IReadOnlyDictionary<string, ShaderPort> Outputs, string? ShaderId, string? ImplementationSource,
    Prim? BaseMaterial, IReadOnlyDictionary<string, string> SdrMetadata);

public sealed partial class Prim
{
    /// <summary>Capture shader identity, base material and all ports at one revision.</summary>
    public Shading InspectShading(bool authoredOnly = false) => Stage.ReadShading(Path, authoredOnly);

    /// <summary>Resolve surface, displacement or volume in context order, then universal.</summary>
    public ShadingTrace GetMaterialTerminal(string terminal = "surface", IReadOnlyList<string>? contexts = null) =>
        Stage.MaterialTerminal(Path, terminal, contexts);
}

public sealed partial class Stage
{
    private static T[] BorrowedList<T>(nint pointer, Func<string, string, T> make)
    {
        using var list = new NativeHandle(pointer, static _ => { });
        return CopyList(list, make);
    }

    private static string[] Paths(nint pointer) => BorrowedList(pointer, static (path, _) => path);

    private static Dictionary<string, string> Metadata(nint pointer) =>
        BorrowedList(pointer, static (key, value) => (key, value)).ToDictionary(p => p.key, p => p.value);

    internal Shading ReadShading(string path, bool authoredOnly)
    {
        using var name = new PinnedUtf8(path);
        Native.Check(Native.Shading(handle, name.View, authoredOnly ? 1u : 0u, out var pointer, out var error), error);
        using var owner = new NativeHandle(pointer, Native.ShadingFree);
        Native.Check(Native.ShadingView(owner, out var view));
        var inputs = new Dictionary<string, ShaderPort>();
        var outputs = new Dictionary<string, ShaderPort>();
        for (nuint i = 0; i < view.Inputs + view.Outputs; i++)
        {
            Native.Check(Native.ShadingPort(owner, i, out var port));
            var (ports, prefix) = i < view.Inputs ? (inputs, "inputs") : (outputs, "outputs");
            string key = port.Name.Decode();
            var attribute = new PrimAttribute(this, $"{path}.{prefix}:{key}");
            ports.Add(key, new(attribute, key, port.TypeName.Length == 0 ? null : port.TypeName.Decode(),
                port.Authored != 0, Metadata(port.Metadata), Paths(port.Connections), Paths(port.Invalid)));
        }
        return new(inputs, outputs, view.HasId == 0 ? null : view.Id.Decode(),
            view.Implementation.Length == 0 ? null : view.Implementation.Decode(),
            view.Base.Length == 0 ? null : new Prim(this, view.Base.Decode()), Metadata(view.Metadata));
    }

    internal unsafe ShadingTrace MaterialTerminal(string path, string terminal, IReadOnlyList<string>? contexts)
    {
        using var name = new PinnedUtf8(path);
        using var output = new PinnedUtf8(terminal);
        using var names = new PinnedStrings(contexts);
        nint pointer;
        fixed (NativeString* first = names.Views)
            Native.Check(Native.MaterialTerminal(handle, name.View, output.View, first, (nuint)names.Views.Length,
                out pointer, out var error), error);
        return ReadTrace(pointer);
    }

    internal ShadingTrace ValueSources(string path)
    {
        using var name = new PinnedUtf8(path);
        Native.Check(Native.ValueSources(handle, name.View, out var pointer, out var error), error);
        return ReadTrace(pointer);
    }

    private ShadingTrace ReadTrace(nint pointer)
    {
        using var owner = new NativeHandle(pointer, Native.ShadingTraceFree);
        Native.Check(Native.ShadingTraceView(owner, out var view));
        var sources = new ShadingSource[checked((int)view.Count)];
        for (int i = 0; i < sources.Length; i++)
        {
            Native.Check(Native.ShadingTraceSource(owner, (nuint)i, out var row));
            var chain = Paths(row.Chain);
            sources[i] = new(new PrimAttribute(this, chain[^1]),
                row.AuthoredValue != 0 ? "authoredValue" : "shaderOutput", chain);
        }
        return new(sources, BorrowedList(view.Issues, static (kind, at) => new ShadingIssue(kind, at)),
            view.Shader.Length == 0 ? null : new Prim(this, view.Shader.Decode()),
            view.HasContext == 0 ? null : view.Context.Decode());
    }
}

[StructLayout(LayoutKind.Sequential)]
internal readonly record struct NativeShading(NativeString Id, NativeString Implementation, NativeString Base,
    nint Metadata, nuint Inputs, nuint Outputs, uint HasId);

[StructLayout(LayoutKind.Sequential)]
internal readonly record struct NativePort(NativeString Name, NativeString TypeName, nint Metadata,
    nint Connections, nint Invalid, uint Authored);

[StructLayout(LayoutKind.Sequential)]
internal readonly record struct NativeTrace(NativeString Shader, NativeString Context, nint Issues,
    nuint Count, uint HasContext);

[StructLayout(LayoutKind.Sequential)]
internal readonly record struct NativeProducer(nint Chain, uint AuthoredValue);

internal static partial class Native
{
    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_stage_shading")]
    internal static partial uint Shading(NativeHandle stage, NativeString path, uint authoredOnly,
        out nint result, out nint error);

    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_shading_view")]
    internal static partial uint ShadingView(NativeHandle owner, out NativeShading view);

    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_shading_port")]
    internal static partial uint ShadingPort(NativeHandle owner, nuint index, out NativePort view);

    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_shading_free")]
    internal static partial void ShadingFree(nint owner);

    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_stage_material_terminal")]
    internal static unsafe partial uint MaterialTerminal(NativeHandle stage, NativeString path, NativeString terminal,
        NativeString* contexts, nuint count, out nint result, out nint error);

    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_stage_value_sources")]
    internal static partial uint ValueSources(NativeHandle stage, NativeString path, out nint result, out nint error);

    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_shading_trace_view")]
    internal static partial uint ShadingTraceView(NativeHandle owner, out NativeTrace view);

    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_shading_trace_source")]
    internal static partial uint ShadingTraceSource(NativeHandle owner, nuint index, out NativeProducer source);

    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_shading_trace_free")]
    internal static partial void ShadingTraceFree(nint owner);
}
