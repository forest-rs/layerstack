// Copyright 2026 the LayerStack Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

using System.Numerics;

namespace Layerstack;

/// <summary>A schema-declared scalar bound to a pending prim edit.</summary>
public readonly struct ScalarEdit<T>
{
    private readonly PrimEdit prim;
    private readonly string name;
    private readonly Func<T, Scalar> encode;

    internal ScalarEdit(PrimEdit prim, string name, Func<T, Scalar> encode) =>
        (this.prim, this.name, this.encode) = (prim, name, encode);

    /// <summary>Set a default or a sample at stage time.</summary>
    public void Set(T value, double? time = null) => prim.Set(name, encode(value), time);
}

/// <summary>A numeric attribute. Components are copied during Set. Pack matrices
/// row-major and quaternions in X, Y, Z, W order.</summary>
public readonly struct NumericEdit<T> where T : unmanaged
{
    private readonly PrimEdit prim;
    private readonly string name;
    private readonly string type;

    internal NumericEdit(PrimEdit prim, string name, string type) =>
        (this.prim, this.name, this.type) = (prim, name, type);

    /// <summary>Write complete elements with the schema's USD type and role.</summary>
    public void Set(ReadOnlySpan<T> components, double? time = null)
    {
        using var value = NumericValue.Create(type, components);
        prim.Set(name, value, time);
    }
}

/// <summary>A two-component float attribute such as a camera's clipping range.</summary>
public readonly struct Float2Edit
{
    private readonly NumericEdit<float> field;
    internal Float2Edit(PrimEdit prim, string name) => field = new(prim, name, "float2");

    /// <summary>Write both components at the default or a stage time.</summary>
    public void Set(float x, float y, double? time = null) => field.Set([x, y], time);

    /// <summary>Write a vector at the default or a stage time.</summary>
    public void Set(Vector2 value, double? time = null) => Set(value.X, value.Y, time);
}

/// <summary>A float triple with a schema-defined role such as color or point.</summary>
public readonly struct Float3Edit
{
    private readonly NumericEdit<Vector3> field;
    internal Float3Edit(PrimEdit prim, string name, string type) => field = new(prim, name, type);

    /// <summary>Write a vector at the default or a stage time.</summary>
    public void Set(Vector3 value, double? time = null) => field.Set([value], time);

    /// <summary>Write all three components at the default or a stage time.</summary>
    public void Set(float x, float y, float z, double? time = null) => Set(new Vector3(x, y, z), time);
}

/// <summary>A token array such as a skeleton's ordered joint names.</summary>
public readonly struct TokensEdit
{
    private readonly PrimEdit prim;
    private readonly string name;
    internal TokensEdit(PrimEdit prim, string name) => (this.prim, this.name) = (prim, name);

    /// <summary>Copy the tokens into the current edit.</summary>
    public void Set(IReadOnlyList<string> values, double? time = null) => prim.SetTokens(name, values, time);
}

/// <summary>A schema relationship on a pending prim.</summary>
public readonly struct RelationshipEdit
{
    private readonly PrimEdit prim;
    private readonly string name;
    internal RelationshipEdit(PrimEdit prim, string name) => (this.prim, this.name) = (prim, name);

    /// <summary>Replace the explicit list of target paths.</summary>
    public void SetTargets(params string[] targets) => prim.SetTargets(name, targets);
}
