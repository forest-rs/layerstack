// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

using System.Runtime.CompilerServices;
using System.Runtime.InteropServices;

namespace Layerstack;

/// <summary>A detached typed scalar (AttributeValue) or nested dictionary (DictionaryValue).</summary>
public abstract record MetadataValue;

/// <summary>Dictionary entries keyed by literal names. The edit copies them when added.</summary>
public sealed record DictionaryValue(IReadOnlyDictionary<string, MetadataValue> Entries) : MetadataValue;

/// <summary>Set a prim or property field or dictionary entry. Null clears the local opinion.</summary>
public sealed class MetadataEdit(string path, string field, MetadataValue? value, string keyPath = "") : StageEdit(path)
{
    /// <summary>USD metadata field name.</summary>
    public string Field { get; } = field;
    /// <summary>Value to author, or null to clear.</summary>
    public MetadataValue? Value { get; } = value;
    /// <summary>Colon-separated key path, empty for the whole field.</summary>
    public string KeyPath { get; } = keyPath;
}

public sealed partial class PrimEdit
{
    /// <summary>Author a whole field or one key without copying weaker sibling opinions.</summary>
    public void SetMetadata(string field, MetadataValue value, string keyPath = "") =>
        session.Add(new MetadataEdit(Path, field, value ?? throw new ArgumentNullException(nameof(value)), keyPath));

    /// <summary>Clear the local field or key, revealing weaker opinions.</summary>
    public void ClearMetadata(string field, string keyPath = "") =>
        session.Add(new MetadataEdit(Path, field, null, keyPath));
}

public sealed partial class Prim
{
    /// <summary>Read a composed field or a colon-separated dictionary entry. Missing values return null.</summary>
    public MetadataValue? GetMetadata(string field, string keyPath = "") => Stage.GetMetadata(Path, field, keyPath);
}

public sealed partial class Stage
{
    /// <summary>Read composed prim or property metadata. Missing fields and keys return null.</summary>
    public MetadataValue? GetMetadata(string path, string field, string keyPath = "")
    {
        using var site = new PinnedUtf8(path);
        using var name = new PinnedUtf8(field);
        using var key = new PinnedUtf8(keyPath);
        Native.Check(Native.StageMetadata(handle, site.View, name.View, key.View, out var pointer, out var error), error);
        if (pointer == 0)
            return null;
        using var owner = new NativeHandle(pointer, Native.ValueFree);
        return DecodeMetadata(owner);
    }

    private static MetadataValue DecodeMetadata(NativeHandle value)
    {
        var type = Native.ValueType(value).Decode();
        if (type != "dictionary")
        {
            Native.Check(Native.ValueGet(value, out var scalar));
            return new AttributeValue(type, scalar.Decode());
        }
        var count = Native.ValueEntryCount(value);
        var entries = new Dictionary<string, MetadataValue>(checked((int)count), StringComparer.Ordinal);
        for (nuint i = 0; i < count; ++i)
        {
            Native.Check(Native.ValueEntry(value, i, out var entry));
            // Only the outermost snapshot owns the native tree.
            using var child = new NativeHandle(entry.Value, static _ => { });
            entries.Add(entry.Key.Decode(), DecodeMetadata(child));
        }
        return new DictionaryValue(entries);
    }

    private static unsafe NativeHandle EncodeMetadata(MetadataValue value, Func<string, NativeString> pin, int depth = 0)
    {
        nint pointer, error;
        if (value is AttributeValue scalar)
        {
            Native.Check(Native.ValueScalar(pin(scalar.TypeName), EncodeScalar(scalar.Value, pin),
                out pointer, out error), error);
            return new NativeHandle(pointer, Native.ValueFree);
        }
        if (value is not DictionaryValue dictionary)
            throw new ArgumentException("Expected AttributeValue or DictionaryValue.", nameof(value));
        if (depth >= 32)
            throw new ArgumentException("Dictionary nesting exceeds 32 levels.", nameof(value));

        var entries = new NativeDictionaryEntry[dictionary.Entries.Count];
        var children = new List<NativeHandle>(entries.Length);
        try
        {
            foreach (var (key, item) in dictionary.Entries)
            {
                var child = EncodeMetadata(item, pin, depth + 1);
                children.Add(child);
                entries[children.Count - 1] = new(pin(key), child.DangerousGetHandle());
            }
            fixed (NativeDictionaryEntry* first = entries)
                Native.Check(Native.ValueDictionary(first, (nuint)children.Count, out pointer, out error), error);
            return new NativeHandle(pointer, Native.ValueFree);
        }
        finally
        {
            foreach (var child in children)
                child.Dispose();
        }
    }
}

[StructLayout(LayoutKind.Sequential)]
internal readonly record struct NativeDictionaryEntry(NativeString Key, nint Value);

internal static partial class Native
{
    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_stage_metadata")]
    internal static partial uint StageMetadata(NativeHandle stage, NativeString path, NativeString field,
        NativeString key, out nint value, out nint error);

    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_edit_metadata")]
    internal static partial uint EditMetadata(NativeHandle batch, NativeString path, NativeString field,
        NativeString key, nint value, out nint error);

    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_value_scalar")]
    internal static partial uint ValueScalar(NativeString type, NativeScalar scalar, out nint value, out nint error);

    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_value_dictionary")]
    internal static unsafe partial uint ValueDictionary(NativeDictionaryEntry* entries, nuint count,
        out nint value, out nint error);

    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_value_entry_count")]
    internal static partial nuint ValueEntryCount(NativeHandle value);

    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_value_entry")]
    internal static partial uint ValueEntry(NativeHandle value, nuint index, out NativeDictionaryEntry entry);
}
