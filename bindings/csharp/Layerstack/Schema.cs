// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

using System.Runtime.CompilerServices;
using System.Runtime.InteropServices;

namespace Layerstack;

/// <summary>How the USD schema is registered.</summary>
public enum SchemaKind : uint { Unknown, ConcreteTyped, AbstractTyped, SingleApply, MultipleApply }

/// <summary>Whether a property is an attribute or a relationship.</summary>
public enum PropertyKind : uint { Attribute = 1, Relationship }

/// <summary>Independent facts about a composed property declaration.</summary>
[Flags]
public enum PropertyFlags : uint
{
    Authored = 1,
    SchemaDefined = 2,
    Custom = 4,
    Uniform = 8,
    HasFallback = 16,
}

/// <summary>Type reference from the stage's schema registry.</summary>
public sealed record RegisteredSchema(string Name, SchemaKind Kind);

/// <summary>An applied API and its optional multiple-apply instance.</summary>
public sealed record AppliedSchema(string Name, string? Instance);

/// <summary>A USD property declaration as the stage composes it.</summary>
public sealed record PropertyInfo(string Name, string? TypeName, PropertyKind Kind, PropertyFlags Flags);

/// <summary>Independent snapshot of a registered schema or a composed prim's schema.</summary>
public sealed record SchemaSnapshot(
    string? TypeName, string? SchemaType, SchemaKind Kind, IReadOnlyList<string> Ancestry,
    IReadOnlyList<AppliedSchema> Applied, IReadOnlyList<PropertyInfo> Properties)
{
    /// <summary>Checks typed inheritance against the effective schema.</summary>
    public bool IsA(string schema) => Ancestry.Contains(schema, StringComparer.Ordinal);

    /// <summary>Checks for an applied API, optionally with an exact instance name.</summary>
    public bool HasApi(string schema, string? instance = null) =>
        Applied.Any(api => api.Name == schema && (instance is null || api.Instance == instance));
}

/// <summary>The source selected by USD value resolution.</summary>
public enum ValueSourceKind : uint { None, Fallback, Default, Samples, Spline, Clips }

/// <summary>How a query found its value, including whether a fallback seeded authored sparse data.</summary>
public readonly record struct ValueSource(ValueSourceKind Kind, bool HasValue, bool SeededByFallback);

public sealed partial class Stage
{
    /// <summary>Lists the typed and applied schemas registered on this stage.</summary>
    public RegisteredSchema[] Schemas()
    {
        Native.Check(Native.Schemas(handle, out var pointer, out var error), error);
        return CopyList(pointer, static (name, kind) => new RegisteredSchema(name, kind switch
        {
            "concreteTyped" => SchemaKind.ConcreteTyped,
            "abstractTyped" => SchemaKind.AbstractTyped,
            "singleApplyApi" => SchemaKind.SingleApply,
            "multipleApplyApi" => SchemaKind.MultipleApply,
            _ => SchemaKind.Unknown,
        }));
    }

    /// <summary>Reads a registered definition. API templates may include instance placeholders.</summary>
    public SchemaSnapshot SchemaDefinition(string name) => ReadSchema(name, registry: true);

    /// <summary>Inspects the prim's effective schema and its composed property declarations.</summary>
    public SchemaSnapshot InspectSchema(string primPath) => ReadSchema(primPath, registry: false);

    /// <summary>Explains a composed attribute value independently of whether its property is authored.</summary>
    public ValueSource GetValueSource(string path, double? time = null)
    {
        using var text = new PinnedUtf8(path);
        Native.Check(Native.ReadValueSource(handle, text.View, NativeTime.From(time), out var source, out var error), error);
        return new((ValueSourceKind)source.Kind, source.HasValue != 0, source.SeededByFallback != 0);
    }

    /// <summary>Returns the relationship's composed target paths in list order.</summary>
    public string[] RelationshipTargets(string path)
    {
        using var text = new PinnedUtf8(path);
        Native.Check(Native.RelationshipTargets(handle, text.View, out var pointer, out var error), error);
        return CopyList(pointer, static (target, _) => target);
    }

    private SchemaSnapshot ReadSchema(string name, bool registry)
    {
        using var text = new PinnedUtf8(name);
        var status = registry
            ? Native.SchemaDefinition(handle, text.View, out var pointer, out var error)
            : Native.InspectSchema(handle, text.View, out pointer, out error);
        Native.Check(status, error);
        using var schema = new NativeHandle(pointer, Native.SchemaFree);
        Native.Check(Native.SchemaView(schema, out var view));

        var ancestry = new string[checked((int)view.AncestryCount)];
        for (var i = 0; i < ancestry.Length; i++)
        {
            Native.Check(Native.SchemaAncestor(schema, (nuint)i, out var ancestor));
            ancestry[i] = ancestor.Decode();
        }

        var applied = new AppliedSchema[checked((int)view.AppliedCount)];
        for (var i = 0; i < applied.Length; i++)
        {
            Native.Check(Native.SchemaApplied(schema, (nuint)i, out var api));
            applied[i] = new(api.Name.Decode(), Optional(api.Detail));
        }

        var properties = new PropertyInfo[checked((int)view.PropertyCount)];
        for (var i = 0; i < properties.Length; i++)
        {
            Native.Check(Native.SchemaProperty(schema, (nuint)i, out var property));
            properties[i] = new(property.Name.Decode(), Optional(property.TypeName), (PropertyKind)property.Kind, (PropertyFlags)property.Flags);
        }

        return new(Optional(view.TypeName), Optional(view.SchemaType), (SchemaKind)view.Kind, ancestry, applied, properties);
    }

    private static string? Optional(NativeString text) => text.Length == 0 ? null : text.Decode();
}

[StructLayout(LayoutKind.Sequential)]
internal readonly record struct NativeSchemaView(
    NativeString TypeName, NativeString SchemaType, uint Kind,
    nuint AncestryCount, nuint AppliedCount, nuint PropertyCount);

[StructLayout(LayoutKind.Sequential)]
internal readonly record struct NativeProperty(
    NativeString Name, NativeString TypeName, uint Kind, uint Flags);

[StructLayout(LayoutKind.Sequential)]
internal readonly record struct NativeSource(uint Kind, uint HasValue, uint SeededByFallback);

internal static partial class Native
{
    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_stage_schemas")]
    internal static partial uint Schemas(NativeHandle stage, out nint result, out nint error);

    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_stage_schema_definition")]
    internal static partial uint SchemaDefinition(NativeHandle stage, NativeString name, out nint result, out nint error);

    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_stage_inspect_schema")]
    internal static partial uint InspectSchema(NativeHandle stage, NativeString path, out nint result, out nint error);

    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_stage_value_source")]
    internal static partial uint ReadValueSource(NativeHandle stage, NativeString path, NativeTime time, out NativeSource source, out nint error);

    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_stage_relationship_targets")]
    internal static partial uint RelationshipTargets(NativeHandle stage, NativeString path, out nint result, out nint error);

    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_schema_view")]
    internal static partial uint SchemaView(NativeHandle schema, out NativeSchemaView view);

    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_schema_ancestor")]
    internal static partial uint SchemaAncestor(NativeHandle schema, nuint index, out NativeString ancestor);

    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_schema_applied")]
    internal static partial uint SchemaApplied(NativeHandle schema, nuint index, out NativeListEntry api);

    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_schema_property")]
    internal static partial uint SchemaProperty(NativeHandle schema, nuint index, out NativeProperty property);

    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_schema_free")]
    internal static partial void SchemaFree(nint schema);
}
