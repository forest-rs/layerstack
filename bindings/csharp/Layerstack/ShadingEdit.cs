// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

using System.Runtime.CompilerServices;
using System.Runtime.InteropServices;

namespace Layerstack;

internal sealed class ShaderScalarEdit(string path, string typeName, Scalar value, double? time) : StageEdit(path)
{
    internal string TypeName { get; } = typeName;
    internal Scalar Value { get; } = value;
    internal double? Time { get; } = time;
}

public sealed partial class PrimEdit
{
    /// <summary>Declare a typed shading input and return its absolute path for connections.</summary>
    public string CreateInput(string name, string typeName) => CreatePort($"inputs:{name}", typeName);

    /// <summary>Declare a typed shading output and return its absolute path for connections.</summary>
    public string CreateOutput(string name, string typeName) => CreatePort($"outputs:{name}", typeName);

    private string CreatePort(string port, string typeName)
    {
        string path = $"{Path}.{port}";
        session.AppendScene(batch =>
        {
            using var property = new PinnedUtf8(path);
            using var type = new PinnedUtf8(typeName);
            Native.Check(Native.CreatePort(batch, property.View, type.View, out var error), error);
        });
        return path;
    }

    /// <summary>Bind a material path, applying MaterialBindingAPI as needed.
    /// Use strongerThanDescendants, weakerThanDescendants or empty for fallback.</summary>
    public void BindMaterial(string material, string purpose = "", string strength = "") => session.AppendScene(batch =>
    {
        using var path = new PinnedUtf8(Path);
        using var target = new PinnedUtf8(material);
        using var token = new PinnedUtf8(purpose);
        using var opinion = new PinnedUtf8(strength);
        Native.Check(Native.BindMaterial(batch, path.View, target.View, token.View, opinion.View, out var error), error);
    });

    /// <summary>Block this prim's direct material binding for one purpose.</summary>
    public void UnbindMaterial(string purpose = "") => session.AppendScene(batch =>
    {
        using var path = new PinnedUtf8(Path);
        using var token = new PinnedUtf8(purpose);
        Native.Check(Native.UnbindMaterial(batch, path.View, token.View, out var error), error);
    });

    /// <summary>Create or validate an input and write a scalar of the specified USD type.</summary>
    public void SetShaderInput(string name, string typeName, Scalar value, double? time = null) =>
        session.Add(new ShaderScalarEdit($"{Path}.inputs:{name}", typeName, value, time));

    /// <summary>Create or validate an input using the numeric value's type. The batch retains the value.</summary>
    public void SetShaderInput(string name, NumericValue value, double? time = null) => session.AppendScene(batch =>
    {
        using var path = new PinnedUtf8($"{Path}.inputs:{name}");
        Native.Check(Native.SetShaderInputNumeric(batch, path.View, NativeTime.From(time), value.Handle,
            out var error), error);
    });

    /// <summary>Connect inputs:name or outputs:name to an absolute shading attribute path.
    /// Supply the destination type to create or validate the port. Mode is replace, prepend or append.</summary>
    public void ConnectToSource(string port, string source, string typeName = "", string mode = "replace") =>
        session.AppendScene(batch =>
        {
            using var path = new PinnedUtf8($"{Path}.{port}");
            using var target = new PinnedUtf8(source);
            using var type = new PinnedUtf8(typeName);
            using var modification = new PinnedUtf8(mode);
            Native.Check(Native.ConnectToSource(batch, path.View, target.View, type.View, modification.View,
                out var error), error);
        });

    /// <summary>Disconnect one source path or block all connections when omitted.</summary>
    public void DisconnectSource(string port, string source = "") => session.AppendScene(batch =>
    {
        using var path = new PinnedUtf8($"{Path}.{port}");
        using var target = new PinnedUtf8(source);
        Native.Check(Native.DisconnectSource(batch, path.View, target.View, out var error), error);
    });
}

internal static partial class Native
{
    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_edit_bind_material")]
    internal static partial uint BindMaterial(NativeHandle batch, NativeString path, NativeString material,
        NativeString purpose, NativeString strength, out nint error);

    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_edit_unbind_material")]
    internal static partial uint UnbindMaterial(NativeHandle batch, NativeString path, NativeString purpose,
        out nint error);

    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_edit_set_shader_input")]
    internal static partial uint SetShaderInput(NativeHandle batch, NativeString path, NativeString typeName,
        NativeTime time, NativeScalar value, out nint error);

    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_edit_set_shader_input_numeric")]
    internal static partial uint SetShaderInputNumeric(NativeHandle batch, NativeString path, NativeTime time,
        NativeHandle value, out nint error);

    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_edit_create_port")]
    internal static partial uint CreatePort(NativeHandle batch, NativeString path, NativeString typeName,
        out nint error);

    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_edit_connect_to_source")]
    internal static partial uint ConnectToSource(NativeHandle batch, NativeString path, NativeString source,
        NativeString typeName, NativeString mode, out nint error);

    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_edit_disconnect_source")]
    internal static partial uint DisconnectSource(NativeHandle batch, NativeString path, NativeString source,
        out nint error);
}
