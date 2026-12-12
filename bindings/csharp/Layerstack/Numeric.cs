// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

using System.Runtime.CompilerServices;
using System.Runtime.InteropServices;

namespace Layerstack;

/// <summary>The individual scalar storage for a packed numeric value.</summary>
public enum NumericKind : uint { Bool = 1, U8, I32, U32, I64, U64, HalfBits, F32, F64 }

/// <summary>The declared USD type and native layout of a numeric snapshot.</summary>
/// <param name="TypeName">USD type name with its role and array suffix.</param>
/// <param name="Kind">Scalar storage type.</param>
/// <param name="ElementCount">Logical values in the buffer.</param>
/// <param name="Components">Scalars per value.</param>
/// <param name="Dimension0">Vector width or matrix row count. Zero for a scalar element.</param>
/// <param name="Dimension1">Matrix column count. Zero for other shapes.</param>
/// <param name="IsArray">Whether the declared USD value is an array.</param>
public sealed record NumericLayout(
    string TypeName, NumericKind Kind, nuint ElementCount, nuint Components,
    nuint Dimension0, nuint Dimension1, bool IsArray);

/// <summary>A native numeric snapshot independent of the stage it came from.</summary>
public sealed class NumericValue : IDisposable
{
    internal NumericValue(nint pointer)
    {
        Handle = new(pointer, Native.NumericFree);
        try
        {
            Native.Check(Native.NumericView(pointer, out var view));
            Layout = new(view.TypeName.Decode(), (NumericKind)view.ScalarKind, view.ElementCount,
                         view.Components, view.Dimension0, view.Dimension1, view.IsArray != 0);
        }
        catch
        {
            Handle.Dispose();
            throw;
        }
    }

    internal NativeHandle Handle { get; }
    public NumericLayout Layout { get; }

    /// <summary>Copies a managed buffer into an owned USD value of the declared type.</summary>
    public static unsafe NumericValue Create<T>(
        string typeName, T[] components, NumericKind? kind = null) where T : unmanaged
    {
        var storage = kind ?? DefaultKind<T>();
        RequireKind<T>(storage);
        Native.RequireAbi();
        using var type = new PinnedUtf8(typeName);
        fixed (T* data = components)
        {
            Native.Check(Native.NumericCreate(type.View, (uint)storage, data, (nuint)components.Length,
                                               out var pointer, out var error), error);
            return new(pointer);
        }
    }

    /// <summary>Copies packed components. Matrices are row-major and quaternions imaginary-first.</summary>
    public unsafe T[] Copy<T>() where T : unmanaged
    {
        RequireKind<T>(Layout.Kind);
        var retained = false;
        try
        {
            Handle.DangerousAddRef(ref retained);
            Native.Check(Native.NumericView(Handle.DangerousGetHandle(), out var view));
            var count = checked((int)(view.ElementCount * view.Components));
            return new ReadOnlySpan<T>((void*)view.Data, count).ToArray();
        }
        finally
        {
            if (retained)
                Handle.DangerousRelease();
        }
    }

    private static NumericKind DefaultKind<T>() where T : unmanaged
    {
        var type = typeof(T);
        if (type == typeof(byte)) return NumericKind.U8;
        if (type == typeof(int)) return NumericKind.I32;
        if (type == typeof(uint)) return NumericKind.U32;
        if (type == typeof(long)) return NumericKind.I64;
        if (type == typeof(ulong)) return NumericKind.U64;
        if (type == typeof(ushort) || type == typeof(Half)) return NumericKind.HalfBits;
        if (type == typeof(float)) return NumericKind.F32;
        if (type == typeof(double)) return NumericKind.F64;
        throw new ArgumentException($"Unsupported packed component type {type.Name}.");
    }

    private static void RequireKind<T>(NumericKind kind) where T : unmanaged
    {
        if (kind != DefaultKind<T>() && !(kind == NumericKind.Bool && typeof(T) == typeof(byte)))
            throw new ArgumentException($"Packed storage {kind} does not match {typeof(T).Name}.");
    }

    public void Dispose() => Handle.Dispose();
}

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

public sealed partial class Stage
{
    /// <summary>Reads a numeric value, which can outlive the stage or be shared into an edit.</summary>
    public NumericValue ReadNumeric(string path, double? time = null)
    {
        using var text = new PinnedUtf8(path);
        Native.Check(Native.ReadNumeric(handle, text.View, NativeTime.From(time),
                                        out var pointer, out var error), error);
        return new(pointer);
    }

    /// <summary>Applies scalar and numeric defaults or samples together in one transaction.</summary>
    public void ApplyValues(Layer layer, params ValueEdit[] edits) => ApplyEdits(layer, edits);

    /// <summary>Applies prim definitions, API schemas and values together in order.</summary>
    public unsafe void ApplyEdits(Layer layer, params StageEdit[] edits)
    {
        var pins = new List<PinnedUtf8>();
        var retained = new List<NativeHandle>(edits.Length);
        try
        {
            NativeString Pin(string text)
            {
                var pin = new PinnedUtf8(text);
                pins.Add(pin);
                return pin.View;
            }

            var batch = new NativeStageEdit[edits.Length];
            for (var i = 0; i < batch.Length; i++)
            {
                var edit = edits[i];
                var path = Pin(edit.Path);
                switch (edit)
                {
                    case ValueEdit { Numeric: { } numeric } value:
                        var borrowed = false;
                        numeric.Handle.DangerousAddRef(ref borrowed);
                        if (borrowed)
                            retained.Add(numeric.Handle);
                        batch[i] = new(2, path, default, default, NativeTime.From(value.Time),
                                       default, numeric.Handle.DangerousGetHandle());
                        break;
                    case ValueEdit value:
                        batch[i] = new(1, path, default, default, NativeTime.From(value.Time),
                                       EncodeScalar(value.Scalar!, Pin), 0);
                        break;
                    case DefinePrimEdit define:
                        batch[i] = new(3, path, Pin(define.Schema), default, default, default, 0);
                        break;
                    case ApplySchemaEdit apply:
                        var instance = apply.Instance is { } name ? Pin(name) : default;
                        batch[i] = new(4, path, Pin(apply.Schema), instance, default, default, 0);
                        break;
                }
            }
            fixed (NativeStageEdit* input = batch)
                Native.Check(Native.ApplyEdits(handle, layer.Handle, input, (nuint)batch.Length, out var error), error);
        }
        finally
        {
            foreach (var owner in retained)
                owner.DangerousRelease();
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
internal readonly record struct NativeNumericView(
    NativeString TypeName, nint Data, nuint ElementCount, nuint Components,
    nuint Dimension0, nuint Dimension1, uint ScalarKind, uint IsArray);

[StructLayout(LayoutKind.Sequential)]
internal readonly record struct NativeStageEdit(
    uint Kind, NativeString Path, NativeString Schema, NativeString Instance,
    NativeTime Time, NativeScalar Scalar, nint Numeric);

internal static partial class Native
{
    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_numeric_create")]
    internal static unsafe partial uint NumericCreate(
        NativeString typeName, uint scalarKind, void* data, nuint count, out nint value, out nint error);

    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_stage_read_numeric")]
    internal static partial uint ReadNumeric(
        NativeHandle stage, NativeString path, NativeTime time, out nint value, out nint error);

    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_numeric_view")]
    internal static partial uint NumericView(nint value, out NativeNumericView view);

    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_stage_apply_edits")]
    internal static unsafe partial uint ApplyEdits(
        NativeHandle stage, NativeHandle layer, NativeStageEdit* edits, nuint count, out nint error);

    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_numeric_free")]
    internal static partial void NumericFree(nint value);
}
