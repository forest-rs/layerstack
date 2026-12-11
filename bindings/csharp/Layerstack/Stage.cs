// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

namespace Layerstack;

/// <summary>A failure from the native Layerstack library.</summary>
public sealed class LayerstackException(uint status, string code, string message) : Exception(message)
{
    /// <summary>The stable native status.</summary>
    public uint Status { get; } = status;
    /// <summary>The symbolic error code.</summary>
    public string Code { get; } = code;
    /// <summary>Whether an edit took effect before a subsequent asset load failed.</summary>
    public bool EditApplied => Status == 6;
}

/// <summary>A scalar value to read from or write to an attribute.</summary>
public abstract record Scalar
{
    public sealed record Boolean(bool Value) : Scalar;
    public sealed record Signed(long Value) : Scalar;
    public sealed record Unsigned(ulong Value) : Scalar;
    public sealed record Real(double Value) : Scalar;
    public sealed record String(string Value) : Scalar;
    public sealed record Token(string Value) : Scalar;
    public sealed record Asset(string Value) : Scalar;
}

/// <summary>The USD type and scalar value of an attribute.</summary>
public sealed record AttributeValue(string TypeName, Scalar Value);

/// <summary>A prim visited by default USD traversal.</summary>
public sealed record PrimInfo(string Path, string TypeName);

/// <summary>An asset the host has yet to supply or mark absent.</summary>
public sealed record AssetRequest(string Identifier, string AuthoredPath);

/// <summary>A default value edit on an existing attribute.</summary>
public sealed record DefaultEdit(string Path, Scalar Value);

/// <summary>The output layer's encoding.</summary>
public enum LayerFormat : uint
{
    Usda = 1,
    Usdc = 2,
}

/// <summary>A layer selection that can be passed back to its owning stage.</summary>
public sealed class Layer : IDisposable
{
    internal Layer(nint pointer)
    {
        Handle = new(pointer, Native.LayerFree);
        Identifier = Native.LayerIdentifier(Handle).Decode();
    }

    internal NativeHandle Handle { get; }
    /// <summary>The source identifier recorded when this layer was selected.</summary>
    public string Identifier { get; }
    public void Dispose() => Handle.Dispose();
}

/// <summary>Owned, renderer-ready arrays with no stage lifetime dependency.</summary>
public sealed record MeshBuffers(float[] Positions, float[] Normals, float[]? St, uint[] Indices, uint[] TriangleFaces)
{
    public int VertexCount => Positions.Length / 3;
}

/// <summary>A native Layerstack stage. Dispose it when the document is closed.</summary>
public sealed partial class Stage : IDisposable
{
    private readonly NativeHandle handle;

    private Stage(nint pointer) => handle = new(pointer, Native.StageFree);

    /// <summary>Opens a stage file and reads dependencies through the filesystem.</summary>
    public static Stage Open(string path)
    {
        Native.RequireAbi();
        using var text = new PinnedUtf8(path);
        Native.Check(Native.OpenFile(text.View, out var pointer, out var error), error);
        return new(pointer);
    }

    /// <summary>Opens bytes and leaves dependency transport to the caller.</summary>
    public static unsafe Stage OpenBytes(string identifier, ReadOnlySpan<byte> bytes)
    {
        Native.RequireAbi();
        using var text = new PinnedUtf8(identifier);
        fixed (byte* data = bytes)
        {
            Native.Check(Native.OpenBytes(text.View, data, checked((nuint)bytes.Length), out var pointer, out var error), error);
            return new(pointer);
        }
    }

    /// <summary>Selects the root layer. Dispose the returned selection.</summary>
    public Layer RootLayer()
    {
        Native.Check(Native.RootLayer(handle, out var pointer, out var error), error);
        return new(pointer);
    }

    /// <summary>Selects a local layer by its exact storage identifier.</summary>
    public Layer LocalLayer(string identifier)
    {
        using var text = new PinnedUtf8(identifier);
        Native.Check(Native.LocalLayer(handle, text.View, out var pointer, out var error), error);
        return new(pointer);
    }

    /// <summary>Returns a snapshot of the default composed traversal.</summary>
    public PrimInfo[] Prims()
    {
        Native.Check(Native.Prims(handle, out var pointer, out var error), error);
        return CopyList(pointer, static (name, detail) => new PrimInfo(name, detail));
    }

    /// <summary>Lists dependencies for a stage opened from bytes.</summary>
    public AssetRequest[] PendingAssets()
    {
        Native.Check(Native.PendingAssets(handle, out var pointer, out var error), error);
        return CopyList(pointer, static (name, detail) => new AssetRequest(name, detail));
    }

    /// <summary>Supplies bytes or confirms absence with null. Call LoadSupplied to compose.</summary>
    public unsafe void SupplyAsset(string identifier, byte[]? bytes)
    {
        using var text = new PinnedUtf8(identifier);
        fixed (byte* data = bytes)
        {
            var length = checked((nuint)(bytes?.Length ?? 0));
            Native.Check(Native.SupplyAsset(handle, text.View, data, length, bytes is null ? 0u : 1u, out var error), error);
        }
    }

    /// <summary>Reads supplied dependencies and updates composition.</summary>
    public void LoadSupplied() => Native.Check(Native.LoadSupplied(handle, out var error), error);

    /// <summary>Reads a composed scalar at default time or a finite time code.</summary>
    public AttributeValue ReadScalar(string path, double? time = null)
    {
        using var text = new PinnedUtf8(path);
        Native.Check(Native.ReadScalar(handle, text.View, NativeTime.From(time), out var pointer, out var error), error);
        using var value = new NativeHandle(pointer, Native.ValueFree);
        Native.Check(Native.ValueGet(value, out var scalar));
        return new(Native.ValueType(value).Decode(), scalar.Decode());
    }

    /// <summary>Authors all defaults as one transaction in the selected local layer.</summary>
    public unsafe void ApplyDefaults(Layer layer, params DefaultEdit[] edits)
    {
        var pins = new List<PinnedUtf8>();
        try
        {
            NativeString Pin(string text)
            {
                var pin = new PinnedUtf8(text);
                pins.Add(pin);
                return pin.View;
            }

            var batch = new NativeEdit[edits.Length];
            for (var i = 0; i < batch.Length; i++)
            {
                var edit = edits[i];
                var scalar = edit.Value switch
                {
                    Scalar.Boolean value => new NativeScalar(1, 0, value.Value ? 1u : 0u, 0, default),
                    Scalar.Signed value => new NativeScalar(2, value.Value, 0, 0, default),
                    Scalar.Unsigned value => new NativeScalar(3, 0, value.Value, 0, default),
                    Scalar.Real value => new NativeScalar(4, 0, 0, value.Value, default),
                    Scalar.String value => new NativeScalar(5, 0, 0, 0, Pin(value.Value)),
                    Scalar.Token value => new NativeScalar(6, 0, 0, 0, Pin(value.Value)),
                    Scalar.Asset value => new NativeScalar(7, 0, 0, 0, Pin(value.Value)),
                    _ => throw new ArgumentException("Unknown scalar type.", nameof(edits)),
                };
                batch[i] = new(Pin(edit.Path), scalar);
            }
            fixed (NativeEdit* input = batch)
            {
                Native.Check(Native.ApplyDefaults(handle, layer.Handle, input, checked((nuint)batch.Length), out var error), error);
            }
        }
        finally
        {
            foreach (var pin in pins)
                pin.Dispose();
        }
    }

    /// <summary>Encodes just the selected layer without writing a file.</summary>
    public byte[] ExportLayer(Layer layer, LayerFormat format = LayerFormat.Usda)
    {
        Native.Check(Native.ExportLayer(handle, layer.Handle, (uint)format, out var pointer, out var error), error);
        using var bytes = new NativeHandle(pointer, Native.BytesFree);
        return Native.BytesView(bytes).Bytes.ToArray();
    }

    /// <summary>Triangulates a mesh and copies its packed arrays into managed memory.</summary>
    public MeshBuffers ReadMesh(string path, double? time = null)
    {
        using var text = new PinnedUtf8(path);
        Native.Check(Native.ReadMesh(handle, text.View, NativeTime.From(time), out var pointer, out var error), error);
        using var mesh = new NativeHandle(pointer, Native.MeshFree);
        Native.Check(Native.MeshView(mesh, out var view));
        return view.Copy();
    }

    private static T[] CopyList<T>(nint pointer, Func<string, string, T> make)
    {
        using var list = new NativeHandle(pointer, Native.ListFree);
        var results = new T[checked((int)Native.ListCount(list))];
        for (var i = 0; i < results.Length; i++)
        {
            Native.Check(Native.ListGet(list, checked((nuint)i), out var entry));
            results[i] = make(entry.Name.Decode(), entry.Detail.Decode());
        }
        return results;
    }

    public void Dispose() => handle.Dispose();
}
