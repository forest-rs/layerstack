// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

using System.Runtime.CompilerServices;
using System.Runtime.InteropServices;

namespace Layerstack;

/// <summary>An operation in an ordered stage edit batch.</summary>
public abstract class StageEdit
{
    private protected StageEdit(string path) => Path = path;

    /// <summary>Absolute stage path for the prim or property being edited.</summary>
    public string Path { get; }
}

/// <summary>Defines an absolute prim and any undefined ancestors.</summary>
public sealed class DefinePrimEdit(string path, string schema = "") : StageEdit(path)
{
    /// <summary>The USD type name. An empty name defines an untyped prim.</summary>
    public string Schema { get; } = schema;
}

/// <summary>Applies an API schema already registered with the stage.</summary>
public sealed class ApplySchemaEdit(string path, string schema, string? instance = null) : StageEdit(path)
{
    /// <summary>The API schema name, without an instance suffix.</summary>
    public string Schema { get; } = schema;

    /// <summary>The instance name for a multiple-apply API.</summary>
    public string? Instance { get; } = instance;
}

/// <summary>An attribute value to author at default time or a finite stage time code.</summary>
public sealed class ValueEdit : StageEdit
{
    public ValueEdit(string path, Scalar value, double? time = null) : base(path)
    {
        Time = time;
        Scalar = value ?? throw new ArgumentNullException(nameof(value));
    }

    public ValueEdit(string path, NumericValue value, double? time = null) : base(path)
    {
        Time = time;
        Numeric = value ?? throw new ArgumentNullException(nameof(value));
    }

    public double? Time { get; }
    internal Scalar? Scalar { get; }
    internal NumericValue? Numeric { get; }
}

/// <summary>Declare an attribute with an explicit USD type.</summary>
public sealed class CreateAttributeEdit(string path, string typeName, bool uniform = false, bool custom = true)
    : StageEdit(path)
{
    public string TypeName { get; } = typeName;
    public bool Uniform { get; } = uniform;
    public bool Custom { get; } = custom;
}

/// <summary>Replace explicit relationship targets in stage space.</summary>
public sealed class SetTargetsEdit(string path, params string[] targets) : StageEdit(path)
{
    public string[] Targets { get; } = targets;
}

/// <summary>A changed stage path with an optional field name.</summary>
public sealed record Change(string Kind, string Path, string Field);

/// <summary>Resyncs include ancestors. InfoOnly and Fields apply to the exact path.
/// Affected includes a prim's own properties. SubtreeAffected includes descendants too.</summary>
public sealed record ChangeImpact(bool Resynced, bool InfoOnly, bool Affected, bool SubtreeAffected, string[] Fields);

/// <summary>Owned undo handle. The copied change and load records survive disposal.</summary>
public sealed class EditReceipt : IDisposable
{
    internal NativeHandle Handle { get; }
    /// <summary>The stage-local edit target.</summary>
    public ulong Target { get; }
    /// <summary>Layers written by this transaction.</summary>
    public ulong[] WrittenLayers { get; }
    /// <summary>Structural and field changes from the transaction.</summary>
    public Change[] Changes { get; }
    /// <summary>Dependency loading triggered by this transaction.</summary>
    public LoadReport Load { get; }

    internal unsafe EditReceipt(nint pointer)
    {
        Handle = new(pointer, Native.ReceiptFree);
        try
        {
            Native.Check(Native.ReceiptView(Handle, out var view));
            Target = view.Target;
            WrittenLayers = new ReadOnlySpan<ulong>((void*)view.Written, checked((int)view.WrittenCount)).ToArray();
            Changes = new Change[checked((int)view.ChangeCount)];
            for (var i = 0; i < Changes.Length; i++)
            {
                Native.Check(Native.ReceiptChange(Handle, (nuint)i, out var change));
                Changes[i] = new(change.Kind.Decode(), change.Path.Decode(), change.Field.Decode());
            }
            // The receipt owns the load report and every view into it.
            using var borrowed = new NativeHandle(view.Load, static _ => { });
            Load = Stage.CopyReport(borrowed);
            GC.KeepAlive(Handle);
        }
        catch
        {
            Handle.Dispose();
            throw;
        }
    }

    /// <summary>Query a prim or property path. The first query indexes this receipt.</summary>
    public ChangeImpact Impact(string path)
    {
        using var name = new PinnedUtf8(path);
        Native.Check(Native.ReceiptImpact(Handle, name.View, out var view, out var error), error);
        var fields = new string[checked((int)view.FieldCount)];
        for (var i = 0; i < fields.Length; ++i)
            fields[i] = Changes[checked((int)view.FirstField) + i].Field;
        return new(view.Resynced != 0, view.InfoOnly != 0, view.Affected != 0, view.SubtreeAffected != 0, fields);
    }

    public void Dispose() => Handle.Dispose();
}

public sealed partial class Stage
{
    /// <summary>Apply scalar and numeric defaults or samples together in one transaction.</summary>
    public EditReceipt ApplyValues(Layer layer, params ValueEdit[] edits) => ApplyEdits(layer, edits);

    /// <summary>Apply ordered operations atomically and retain the inverse.</summary>
    public EditReceipt ApplyEdits(Layer layer, params StageEdit[] edits)
    {
        ArgumentNullException.ThrowIfNull(layer);
        using var session = Edit(layer);
        foreach (var edit in edits)
            session.Add(edit);
        return session.Commit();
    }

    /// <summary>Start a single-use edit on the root or a borrowed local layer.</summary>
    public EditSession Edit(Layer? layer = null) => new(this, layer);

    internal EditReceipt Commit(NativeHandle batch, Layer layer)
    {
        Native.Check(Native.Apply(handle, layer.Handle, batch, out var receipt, out var error), error);
        return new(receipt);
    }

    /// <summary>Undo once. Undoing the returned receipt redoes the original edit.</summary>
    public EditReceipt Undo(EditReceipt receipt)
    {
        Native.Check(Native.Undo(handle, receipt.Handle, out var inverse, out var error), error);
        return new(inverse);
    }

    internal static unsafe void Append(NativeHandle batch, StageEdit edit)
    {
        var pins = new List<PinnedUtf8>();
        NativeString Pin(string text)
        {
            var pin = new PinnedUtf8(text);
            pins.Add(pin);
            return pin.View;
        }

        try
        {
            var path = Pin(edit.Path);
            nint error;
            switch (edit)
            {
                case MetadataEdit metadata:
                    using (var value = metadata.Value is null ? null : EncodeMetadata(metadata.Value, Pin))
                        Native.Check(Native.EditMetadata(batch, path, Pin(metadata.Field), Pin(metadata.KeyPath),
                            value?.DangerousGetHandle() ?? 0, out error), error);
                    break;
                case ShaderScalarEdit input:
                    Native.Check(Native.SetShaderInput(batch, path, Pin(input.TypeName), NativeTime.From(input.Time),
                        EncodeScalar(input.Value, Pin), out error), error);
                    break;
                case ValueEdit { Numeric: { } numeric } value:
                    Native.Check(Native.SetNumeric(batch, path, NativeTime.From(value.Time), numeric.Handle,
                        out error), error);
                    break;
                case ValueEdit value:
                    Native.Check(Native.SetScalar(batch, path, NativeTime.From(value.Time),
                        EncodeScalar(value.Scalar!, Pin), out error), error);
                    break;
                case DefinePrimEdit define:
                    Native.Check(Native.DefinePrim(batch, path, Pin(define.Schema), out error), error);
                    break;
                case ApplySchemaEdit apply:
                    var instance = apply.Instance is { } name ? Pin(name) : default;
                    Native.Check(Native.ApplyApi(batch, path, Pin(apply.Schema), instance, out error), error);
                    break;
                case CreateAttributeEdit attribute:
                    Native.Check(Native.CreateAttribute(batch, path, Pin(attribute.TypeName),
                        attribute.Uniform ? 1u : 0u, attribute.Custom ? 1u : 0u, out error), error);
                    break;
                case SetTargetsEdit relation:
                    var targets = relation.Targets.Select(Pin).ToArray();
                    fixed (NativeString* data = targets)
                        Native.Check(Native.SetTargets(batch, path, data, (nuint)targets.Length, out error), error);
                    break;
                default:
                    throw new ArgumentException("Unknown stage edit.", nameof(edit));
            }
        }
        finally
        {
            foreach (var pin in pins)
                pin.Dispose();
        }
    }

    private static NativeScalar EncodeScalar(Scalar scalar, Func<string, NativeString> pin) => scalar switch
    {
        Scalar.Boolean value => new(1, 0, value.Value ? 1u : 0u, 0, default),
        Scalar.Signed value => new(2, value.Value, 0, 0, default),
        Scalar.Unsigned value => new(3, 0, value.Value, 0, default),
        Scalar.Real value => new(4, 0, 0, value.Value, default),
        Scalar.String value => new(5, 0, 0, 0, pin(value.Value)),
        Scalar.Token value => new(6, 0, 0, 0, pin(value.Value)),
        Scalar.Asset value => new(7, 0, 0, 0, pin(value.Value)),
        _ => throw new ArgumentException("Unknown scalar type.", nameof(scalar)),
    };
}

[StructLayout(LayoutKind.Sequential)]
internal readonly record struct NativeReceiptView(
    ulong Target, nint Written, nuint WrittenCount, nuint ChangeCount, nint Load);

[StructLayout(LayoutKind.Sequential)]
internal readonly record struct NativeChangeImpact(
    uint Resynced, uint InfoOnly, uint Affected, uint SubtreeAffected, nuint FirstField, nuint FieldCount);

[StructLayout(LayoutKind.Sequential)]
internal readonly record struct NativeChange(NativeString Kind, NativeString Path, NativeString Field);

internal static partial class Native
{
    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_error_edit_index")]
    internal static partial nuint ErrorEditIndex(NativeHandle error);

    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_layer_id")]
    internal static partial ulong LayerId(NativeHandle layer);

    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_edit_batch_create")]
    internal static partial uint EditBatchCreate(out nint batch, out nint error);

    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_edit_batch_free")]
    internal static partial void EditBatchFree(nint batch);

    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_edit_define_prim")]
    internal static partial uint DefinePrim(
        NativeHandle batch, NativeString path, NativeString schema, out nint error);

    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_edit_apply_api")]
    internal static partial uint ApplyApi(
        NativeHandle batch, NativeString path, NativeString schema, NativeString instance, out nint error);

    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_edit_set_numeric")]
    internal static partial uint SetNumeric(
        NativeHandle batch, NativeString path, NativeTime time, NativeHandle value, out nint error);

    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_edit_set_scalar")]
    internal static partial uint SetScalar(
        NativeHandle batch, NativeString path, NativeTime time, NativeScalar value, out nint error);

    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_edit_create_attribute")]
    internal static partial uint CreateAttribute(
        NativeHandle batch, NativeString path, NativeString typeName, uint uniform, uint custom, out nint error);

    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_edit_set_targets")]
    internal static unsafe partial uint SetTargets(
        NativeHandle batch, NativeString path, NativeString* targets, nuint count, out nint error);

    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_stage_apply")]
    internal static partial uint Apply(
        NativeHandle stage, NativeHandle layer, NativeHandle batch, out nint receipt, out nint error);

    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_stage_undo")]
    internal static partial uint Undo(NativeHandle stage, NativeHandle receipt, out nint inverse, out nint error);

    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_receipt_view")]
    internal static partial uint ReceiptView(NativeHandle receipt, out NativeReceiptView view);

    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_receipt_change")]
    internal static partial uint ReceiptChange(NativeHandle receipt, nuint index, out NativeChange change);

    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_receipt_impact")]
    internal static partial uint ReceiptImpact(NativeHandle receipt, NativeString path, out NativeChangeImpact impact, out nint error);

    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_receipt_free")]
    internal static partial void ReceiptFree(nint receipt);
}
