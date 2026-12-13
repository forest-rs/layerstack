// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

using System.Runtime.CompilerServices;
using System.Runtime.InteropServices;

namespace Layerstack;

/// <summary>Resolved binding. ElementSize is the number of influences per component.</summary>
public sealed record Skinning(string Skeleton, string? Animation, string Method, string Interpolation, int ElementSize);

/// <summary>A skeleton joint in topology order. Root joints have no parent.</summary>
public sealed record Joint(string Name, string? Parent);

/// <summary>One shape in geometry binding order.</summary>
public sealed record BlendShape(string Name, string Target);

[StructLayout(LayoutKind.Sequential)]
internal readonly record struct NativeSkinning(NativeString Skeleton, NativeString Animation,
    NativeString Method, NativeString Interpolation, nuint ElementSize);

internal static partial class Native
{
    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_stage_skinning")]
    internal static partial uint Skinning(NativeHandle stage, NativeString path, out nint owner, out nint error);
    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_skinning_view")]
    internal static partial uint SkinningView(NativeHandle owner, out NativeSkinning value);
    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_skinning_free")]
    internal static partial void SkinningFree(nint owner);
    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_stage_joints")]
    internal static partial uint Joints(NativeHandle stage, NativeString path, out nint list, out nint error);
    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_stage_blend_shapes")]
    internal static partial uint BlendShapes(NativeHandle stage, NativeString path, out nint list, out nint error);
    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_stage_read_tokens")]
    internal static partial uint ReadTokens(NativeHandle stage, NativeString path, NativeTime time, out nint list, out nint error);
    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_stage_skel_sample")]
    internal static partial uint SkelSample(NativeHandle stage, NativeString path, NativeTime time, uint field, out nint value, out nint error);
    [UnmanagedCallConv(CallConvs = [typeof(CallConvCdecl)])]
    [LibraryImport(Library, EntryPoint = "ls_edit_set_tokens")]
    internal static unsafe partial uint SetTokens(NativeHandle batch, NativeString path, NativeTime time, NativeString* values, nuint count, out nint error);
}

public sealed partial class Stage
{
    internal Skinning Skinning(string path)
    {
        using var name = new PinnedUtf8(path);
        Native.Check(Native.Skinning(handle, name.View, out var pointer, out var error), error);
        using var owner = new NativeHandle(pointer, Native.SkinningFree);
        Native.Check(Native.SkinningView(owner, out var value));
        return new(value.Skeleton.Decode(), value.Animation.Length == 0 ? null : value.Animation.Decode(),
            value.Method.Decode(), value.Interpolation.Decode(), checked((int)value.ElementSize));
    }

    internal Joint[] Joints(string path)
    {
        using var name = new PinnedUtf8(path);
        Native.Check(Native.Joints(handle, name.View, out var pointer, out var error), error);
        return CopyList(pointer, static (joint, parent) => new Joint(joint, parent.Length == 0 ? null : parent));
    }

    internal BlendShape[] BlendShapes(string path)
    {
        using var name = new PinnedUtf8(path);
        Native.Check(Native.BlendShapes(handle, name.View, out var pointer, out var error), error);
        return CopyList(pointer, static (shape, target) => new BlendShape(shape, target));
    }

    internal string[] ReadTokens(string path, double? time)
    {
        using var name = new PinnedUtf8(path);
        Native.Check(Native.ReadTokens(handle, name.View, NativeTime.From(time), out var pointer, out var error), error);
        return CopyList(pointer, static (token, _) => token);
    }

    internal NumericValue Sample(string path, double? time, uint field)
    {
        using var name = new PinnedUtf8(path);
        Native.Check(Native.SkelSample(handle, name.View, NativeTime.From(time), field, out var pointer, out var error), error);
        return new(pointer);
    }
}

public sealed partial class Prim
{
    /// <summary>Resolve the inherited skeleton, animation and skinning settings.</summary>
    public Skinning GetSkinning() => Stage.Skinning(Path);

    /// <summary>Read the skeleton's joints and parent names.</summary>
    public Joint[] GetJoints() => Stage.Joints(Path);

    /// <summary>Read the geometry's local shape bindings.</summary>
    public BlendShape[] GetBlendShapes() => Stage.BlendShapes(Path);

    /// <summary>Points after blend shapes and skinning, in skeleton space. Dispose the returned snapshot.</summary>
    public NumericValue DeformedPoints(double? time = null) => Stage.Sample(Path, time, 0);

    /// <summary>Normals after blend shapes and skinning. Dispose the returned snapshot.</summary>
    public NumericValue DeformedNormals(double? time = null) => Stage.Sample(Path, time, 1);

    /// <summary>Geometry-space points before skinning. Dispose the returned snapshot.</summary>
    public NumericValue BlendShapedPoints(double? time = null) => Stage.Sample(Path, time, 2);

    /// <summary>Geometry-space normals before skinning. Dispose the returned snapshot.</summary>
    public NumericValue BlendShapedNormals(double? time = null) => Stage.Sample(Path, time, 3);

    /// <summary>Weights in the geometry binding’s shape order. Dispose the returned snapshot.</summary>
    public NumericValue BlendShapeWeights(double? time = null) => Stage.Sample(Path, time, 4);

    /// <summary>Joint palette in binding order, including any joint remapping. Dispose the returned snapshot.</summary>
    public NumericValue SkinningTransforms(double? time = null) => Stage.Sample(Path, time, 5);

    /// <summary>Geometry bind matrix, one row-major matrix4d. Dispose the returned snapshot.</summary>
    public NumericValue GeomBindTransform(double? time = null) => Stage.Sample(Path, time, 6);

    /// <summary>Flattened joint indices in binding order. Dispose the returned snapshot.</summary>
    public NumericValue JointIndices(double? time = null) => Stage.Sample(Path, time, 7);

    /// <summary>Flattened skinning weights, unnormalized. Dispose the returned snapshot.</summary>
    public NumericValue JointWeights(double? time = null) => Stage.Sample(Path, time, 8);

    /// <summary>Joint transforms relative to parents, on a Skeleton prim. Dispose the returned snapshot.</summary>
    public NumericValue LocalTransforms(double? time = null) => Stage.Sample(Path, time, 9);

    /// <summary>Joint transforms in skeleton space, on a Skeleton prim. Dispose the returned snapshot.</summary>
    public NumericValue SkeletonTransforms(double? time = null) => Stage.Sample(Path, time, 10);

    /// <summary>Local rest transforms on a Skeleton prim. Dispose the returned snapshot.</summary>
    public NumericValue RestTransforms(double? time = null) => Stage.Sample(Path, time, 11);
}

public sealed partial class PrimEdit
{
    /// <summary>Set a declared token array, copying the supplied names.</summary>
    public unsafe void SetTokens(string name, IReadOnlyList<string> values, double? time = null) => session.AppendScene(batch =>
    {
        ArgumentNullException.ThrowIfNull(values);
        using var path = new PinnedUtf8($"{Path}.{name}");
        using var input = new PinnedStrings(values);
        fixed (NativeString* data = input.Views)
            Native.Check(Native.SetTokens(batch, path.View, NativeTime.From(time), data, (nuint)input.Views.Length,
                out var error), error);
    });
}
