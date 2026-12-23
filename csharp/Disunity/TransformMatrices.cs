using Disunity.Hosting;
using Disunity.Native;

namespace UnityEngine;

public partial class Transform
{
    private readonly record struct MatrixInputs(ulong Transform, ulong Rect, ulong ParentMatrix, Transform? Parent,
        (PresentationStamp Stamp, ulong Viewport) ParentExtent);

    /// <summary>How many world matrices were composed from a parent's matrix and local values; tests use it to see
    /// that descendants of an unmoved ancestor keep theirs.</summary>
    internal static long MatrixCompositions;

    private MatrixInputs _matrixInputs;
    private Matrix4x4 _worldMatrix;
    private DisunityTransform _local;
    private Vector3 _worldScale;
    private ulong _worldVersion;
    private ulong _matrixExtent;
    private ulong _layoutViewport;
    private ulong _layoutCamera;
    private bool _usesLayout;

    /// <summary>The chain of the local position, rotation and scale of this transform and its ancestors.</summary>
    public Matrix4x4 localToWorldMatrix
    {
        get { EnsureWorldMatrix(); return _worldMatrix; }
    }

    public Matrix4x4 worldToLocalMatrix => localToWorldMatrix.inverse;

    /// <summary>A number that changes whenever this transform's world matrix does (its own values or any ancestor's).</summary>
    internal ulong WorldPoseVersion
    {
        get { EnsureWorldMatrix(); return _worldVersion; }
    }

    /// <summary>The lengths of the world matrix's axes, which approximate scale under rotated, unevenly scaled ancestors.</summary>
    public Vector3 lossyScale
    {
        get { EnsureWorldMatrix(); return _worldScale; }
    }

    private void EnsureWorldMatrix(int depth = 0)
    {
        var extent = PresentationReadCache.Local(gameObject, PresentationReadRevision.Extent);
        if (MatrixIsCurrent(extent)) return;
        var ancestor = parent;
        if (depth == 64 && ancestor is not null) RefreshDeepAncestors(ancestor);
        else ancestor?.EnsureWorldMatrix(depth + 1);
        RefreshWorldMatrix(ancestor, extent);
    }

    // Extent is propagated to descendants for native TRS and hierarchy changes. A hit
    // can skip even reading the parent link; a miss checks the narrower composition key.
    private bool MatrixIsCurrent(ulong extent) => _worldVersion != 0 && _matrixExtent == extent &&
        (!_usesLayout || (_layoutViewport == DisunityHost.ViewportKey &&
            _layoutCamera == PresentationReadCache.CameraLayoutRevision));

    private static void RefreshDeepAncestors(Transform? ancestor)
    {
        var chain = new Stack<(Transform Node, Transform? Parent, ulong Extent)>();
        while (ancestor is not null)
        {
            var extent = PresentationReadCache.Local(ancestor.gameObject, PresentationReadRevision.Extent);
            if (ancestor.MatrixIsCurrent(extent)) break;
            var parent = ancestor.parent;
            chain.Push((ancestor, parent, extent));
            ancestor = parent;
        }
        while (chain.TryPop(out var entry)) entry.Node.RefreshWorldMatrix(entry.Parent, entry.Extent);
    }

    // A revision on the chain can move without moving anything: a value written and written back, or a parent rectangle
    // resized around a child anchored where it was. When the same parent kept its pose and the local values are the
    // same bits, the world pose is the one already held, so the version stays and descendants keep their matrices.
    private bool Unmoved(MatrixInputs inputs, DisunityTransform local) =>
        _worldVersion != 0 && ReferenceEquals(inputs.Parent, _matrixInputs.Parent) &&
        inputs.ParentMatrix == _matrixInputs.ParentMatrix && SameBits(local, _local);

    private static bool SameBits(DisunityTransform first, DisunityTransform second) =>
        System.Runtime.InteropServices.MemoryMarshal.AsBytes(new ReadOnlySpan<DisunityTransform>(in first))
            .SequenceEqual(System.Runtime.InteropServices.MemoryMarshal.AsBytes(new ReadOnlySpan<DisunityTransform>(in second)));

    private void Compose(Transform? ancestor, DisunityTransform local)
    {
        MatrixCompositions++;
        var matrix = Matrix4x4.TRS(new(local.x, local.y, local.z), new(local.qx, local.qy, local.qz, local.qw),
            new(local.sx, local.sy, local.sz));
        _worldMatrix = ancestor is null ? matrix : ancestor._worldMatrix * matrix;
        _worldScale = _worldMatrix.lossyScale;
        _local = local;
        _worldVersion++;
    }

    private void RefreshWorldMatrix(Transform? ancestor, ulong extent)
    {
        var rectParent = this is RectTransform ? ancestor as RectTransform : null;
        var trs = PresentationReadCache.Local(gameObject, PresentationReadRevision.Transform);
        var layout = rectParent is null ? 0 : PresentationReadCache.Local(gameObject, PresentationReadRevision.Rect);
        var inputs = new MatrixInputs(trs, layout, ancestor?._worldVersion ?? 0, ancestor, rectParent?.ExtentInputs ?? default);
        if (_worldVersion == 0 || inputs != _matrixInputs)
        {
            PresentationReadInstrumentation.Record(PresentationReadKind.WorldMatrix);
            var local = ReadLocal(ancestor);
            if (!Unmoved(inputs, local)) Compose(ancestor, local);
            _matrixInputs = inputs with { ParentExtent = rectParent?.ExtentInputs ?? default };
        }
        _matrixExtent = extent;
        _usesLayout = rectParent is not null || ancestor?._usesLayout == true;
        _layoutViewport = DisunityHost.ViewportKey;
        _layoutCamera = PresentationReadCache.CameraLayoutRevision;
    }
}
