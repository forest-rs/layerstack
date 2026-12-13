// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

using System.Runtime.CompilerServices;
using System.Runtime.InteropServices;

namespace Layerstack;

/// <summary>
/// Collect operations in order. Only Commit writes the layer. Disposing
/// an uncommitted session discards its operations and closes its prim handles.
/// Keep the stage and any explicit edit layer open through commit.
/// </summary>
public sealed partial class EditSession : IDisposable
{
    private readonly Stage stage;
    private readonly Layer? layer;
    private readonly EditTarget? target;
    private readonly NativeHandle batch;
    private readonly object gate = new();

    internal EditSession(Stage stage, Layer? layer, EditTarget? target = null)
    {
        this.stage = stage;
        this.target = target;
        this.layer = layer;
        Native.Check(Native.EditBatchCreate(out var pointer, out var error), error);
        batch = new(pointer, Native.EditBatchFree);
    }

    /// <summary>Append an operation accepted by Stage.ApplyEdits. Inputs are retained immediately.</summary>
    public void Add(StageEdit edit)
    {
        lock (gate)
        {
            ObjectDisposedException.ThrowIf(batch.IsClosed, this);
            Stage.Append(batch, edit);
        }
    }

    // The C contract requires exclusive access while appending, including
    // protection against a concurrent commit or disposal.
    internal void AppendScene(Action<NativeHandle> append)
    {
        lock (gate)
        {
            ObjectDisposedException.ThrowIf(batch.IsClosed, this);
            append(batch);
        }
    }

    /// <summary>Define a prim and any missing ancestors in the current edit.</summary>
    public PrimEdit DefinePrim(string path, string schema = "")
    {
        Add(new DefinePrimEdit(path, schema));
        return Prim(path);
    }

    /// <summary>Define a Material in this edit.</summary>
    public PrimEdit DefineMaterial(string path) => DefinePrim(path, "Material");

    /// <summary>Define a Shader and set its info:id token in this edit.</summary>
    public PrimEdit DefineShader(string path, string shaderId)
    {
        var shader = DefinePrim(path, "Shader");
        shader.Set("info:id", new Scalar.Token(shaderId));
        return shader;
    }

    /// <summary>Define a Mesh in this edit.</summary>
    public PrimEdit DefineMesh(string path) => DefinePrim(path, "Mesh");

    /// <summary>Define an Xform in this edit.</summary>
    public PrimEdit DefineXform(string path) => DefinePrim(path, "Xform");

    /// <summary>Address an existing or pending prim. Existence is checked at commit.</summary>
    public PrimEdit Prim(string path) => new(this, path);

    /// <summary>Set the root layer's up axis to Y or Z.</summary>
    public void SetUpAxis(string axis) => AppendScene(handle =>
    {
        using var text = new PinnedUtf8(axis);
        Native.Check(Native.SetUpAxis(handle, text.View, out var error), error);
    });

    /// <summary>Set the positive, finite length of a scene unit in meters.</summary>
    public void SetMetersPerUnit(double meters) => AppendScene(handle =>
        Native.Check(Native.SetMetersPerUnit(handle, meters, out var error), error));

    /// <summary>Apply once, closing the session even if the transaction is rejected.</summary>
    public EditReceipt Commit()
    {
        lock (gate)
        {
            ObjectDisposedException.ThrowIf(batch.IsClosed, this);
            try
            {
                if (target != null)
                    return stage.Commit(batch, target);
                if (layer != null)
                    return stage.Commit(batch, layer);
                using var root = stage.RootLayer();
                return stage.Commit(batch, root);
            }
            finally
            {
                batch.Dispose();
            }
        }
    }

    /// <summary>Discard any uncommitted edits.</summary>
    public void Dispose()
    {
        lock (gate)
            batch.Dispose();
    }
}

/// <summary>A prim path bound to one open edit session.</summary>
public sealed partial class PrimEdit
{
    private readonly EditSession session;

    internal PrimEdit(EditSession session, string path)
    {
        this.session = session;
        Path = path;
    }

    /// <summary>The absolute stage path of the prim.</summary>
    public string Path { get; }

    /// <summary>Use this top-level prim as the root layer's default prim.</summary>
    public void MakeDefault() => session.AppendScene(batch =>
    {
        using var path = new PinnedUtf8(Path);
        Native.Check(Native.SetDefaultPrim(batch, path.View, out var error), error);
    });

    /// <summary>Prepend an external reference, using the asset's default prim if the target is omitted.</summary>
    public void AddReference(string asset, string target = "") => session.AppendScene(batch =>
    {
        using var path = new PinnedUtf8(Path);
        using var identifier = new PinnedUtf8(asset);
        using var source = new PinnedUtf8(target);
        Native.Check(Native.AddReference(batch, path.View, identifier.View, source.View, out var error), error);
    });

    /// <summary>Prepend an external payload, optionally naming a target prim.</summary>
    public void AddPayload(string asset, string target = "") => session.AppendScene(batch =>
    {
        using var path = new PinnedUtf8(Path);
        using var identifier = new PinnedUtf8(asset);
        using var source = new PinnedUtf8(target);
        Native.Check(Native.AddPayload(batch, path.View, identifier.View, source.View, out var error), error);
    });

    /// <summary>Select a variant or pass null to clear the local opinion.</summary>
    public void SetVariantSelection(string set, string? variant) => session.AppendScene(batch =>
    {
        using var path = new PinnedUtf8(Path);
        using var name = new PinnedUtf8(set);
        using var value = new PinnedUtf8(variant ?? "");
        Native.Check(Native.SetVariantSelection(batch, path.View, name.View, value.View, out var error), error);
    });

    /// <summary>Set the local translate op, optionally at a stage time code.</summary>
    public void Translate(double x, double y, double z, double? time = null) => session.AppendScene(batch =>
    {
        using var path = new PinnedUtf8(Path);
        Native.Check(Native.Translate(batch, path.View, NativeTime.From(time), x, y, z, out var error), error);
    });

    /// <summary>Write a numeric default. Omit indices to block weaker indexing
    /// on an array. An empty array authors empty indices. The batch retains
    /// the value and copies the indices before this call returns.</summary>
    public unsafe void SetPrimvar(string name, NumericValue value, string interpolation,
        int[]? indices = null, int elementSize = 1) => session.AppendScene(batch =>
    {
        ArgumentOutOfRangeException.ThrowIfNegativeOrZero(elementSize);
        using var path = new PinnedUtf8(Path);
        using var key = new PinnedUtf8(name);
        using var mode = new PinnedUtf8(interpolation);
        fixed (int* data = indices)
        {
            var sidecar = new NativePrimvarIndices((nint)data, (nuint)(indices?.Length ?? 0));
            Native.Check(Native.SetPrimvar(batch, path.View, key.View, value.Handle, mode.View, elementSize,
                indices is null ? null : &sidecar, out var error), error);
        }
    });

    /// <summary>Set a scalar attribute by its USD name.</summary>
    public void Set(string name, Scalar value, double? time = null) =>
        session.Add(new ValueEdit($"{Path}.{name}", value, time));

    /// <summary>Set numeric data. The input can be disposed immediately after this call.</summary>
    public void Set(string name, NumericValue value, double? time = null) =>
        session.Add(new ValueEdit($"{Path}.{name}", value, time));

    /// <summary>Remove the local default or one sample at stage time.</summary>
    public void ClearValue(string name, double? time = null) => session.AppendScene(batch =>
    {
        using var path = new PinnedUtf8($"{Path}.{name}");
        Native.Check(Native.ClearValue(batch, path.View, NativeTime.From(time), out var error), error);
    });

    /// <summary>Remove the local default, time samples and spline, revealing weaker opinions.</summary>
    public void ClearAttribute(string name) => session.AppendScene(batch =>
    {
        using var path = new PinnedUtf8($"{Path}.{name}");
        Native.Check(Native.ClearAttribute(batch, path.View, out var error), error);
    });

    /// <summary>Replace local values and animation with a value block.</summary>
    public void BlockValue(string name) => session.AppendScene(batch =>
    {
        using var path = new PinnedUtf8($"{Path}.{name}");
        Native.Check(Native.BlockValue(batch, path.View, out var error), error);
    });

    /// <summary>Suppress weaker animation while allowing a weaker static default.</summary>
    public void BlockAnimation(string name) => session.AppendScene(batch =>
    {
        using var path = new PinnedUtf8($"{Path}.{name}");
        Native.Check(Native.BlockAnimation(batch, path.View, out var error), error);
    });

    /// <summary>Apply a registered API schema to the prim.</summary>
    public void ApplyApi(string schema, string? instance = null) =>
        session.Add(new ApplySchemaEdit(Path, schema, instance));

    /// <summary>Replace explicit relationship targets in stage space.</summary>
    public void SetTargets(string name, params string[] targets) =>
        session.Add(new SetTargetsEdit($"{Path}.{name}", targets));
}

[StructLayout(LayoutKind.Sequential)]
internal readonly record struct NativePrimvarIndices(nint Data, nuint Count);

internal static partial class Native
{
    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_edit_clear_value")]
    internal static partial uint ClearValue(NativeHandle batch, NativeString path, NativeTime time, out nint error);

    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_edit_clear_attribute")]
    internal static partial uint ClearAttribute(NativeHandle batch, NativeString path, out nint error);

    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_edit_block_value")]
    internal static partial uint BlockValue(NativeHandle batch, NativeString path, out nint error);

    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_edit_block_animation")]
    internal static partial uint BlockAnimation(NativeHandle batch, NativeString path, out nint error);

    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_edit_set_primvar")]
    internal static unsafe partial uint SetPrimvar(NativeHandle batch, NativeString path, NativeString name,
        NativeHandle value, NativeString interpolation, int elementSize, NativePrimvarIndices* indices, out nint error);

    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_edit_add_payload")]
    internal static partial uint AddPayload(
        NativeHandle batch, NativeString path, NativeString asset, NativeString target, out nint error);

    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_edit_set_variant_selection")]
    internal static partial uint SetVariantSelection(
        NativeHandle batch, NativeString path, NativeString set, NativeString variant, out nint error);

    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_edit_add_reference")]
    internal static partial uint AddReference(
        NativeHandle batch, NativeString path, NativeString asset, NativeString target, out nint error);

    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_edit_translate")]
    internal static partial uint Translate(
        NativeHandle batch, NativeString path, NativeTime time, double x, double y, double z, out nint error);

    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_edit_set_default_prim")]
    internal static partial uint SetDefaultPrim(NativeHandle batch, NativeString path, out nint error);

    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_edit_set_up_axis")]
    internal static partial uint SetUpAxis(NativeHandle batch, NativeString axis, out nint error);

    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_edit_set_meters_per_unit")]
    internal static partial uint SetMetersPerUnit(NativeHandle batch, double meters, out nint error);
}
