using Disunity.Hosting;
using Disunity.Native;
using UnityEngine;

internal static class SteadyWorldMatrixTests
{
    [ManagedTest("SteadyWorldMatrixTests.Run", Library = LibraryUse.Before, InFullRun = true, Order = 27)]
    internal static void Run()
    {
        DisunityHost.LoadWorld();
        try
        {
            var root = Child(null);
            var branch = Child(root);
            var leaf = Child(branch);
            var sibling = Child(root);
            Pose(leaf, 0, 1);
            Pose(sibling, 0, 1);
            var sameFrame = Count(() => { Pose(leaf, 0, 1); Pose(sibling, 0, 1); });
            DisunityHost.Step(0.05f);
            var nextFrame = Count(() => Pose(leaf, 0, 1));
            branch.localPosition = new(4, 0, 0);
            var managed = Count(() => { Pose(leaf, 4, 1); Pose(sibling, 0, 1); });
            MoveNative(branch, 7, 3);
            var native = Count(() => Pose(leaf, 7, 3));
            leaf.SetParent(sibling, false);
            var reparent = Count(() => Pose(leaf, 0, 1));
            ReparentNative(leaf, branch);
            var nativeReparent = Count(() => Pose(leaf, 7, 3));
#if DEBUG
            Console.WriteLine($"World matrix compositions: same frame {sameFrame}, next frame {nextFrame}, managed {managed}, native {native}, reparent {reparent}, native reparent {nativeReparent}");
            Expect.Equal((0, 0, 2, 2, 1, 1), (sameFrame, nextFrame, managed, native, reparent, nativeReparent),
                "only nodes at and below the changed link recompose");
#endif
        }
        finally { DisunityHost.UnloadWorld(); }
    }

    private static Transform Child(Transform? parent)
    {
        var node = new GameObject().transform;
        if (parent is not null) node.SetParent(parent, false);
        return node;
    }

    private static void Pose(Transform node, float x, float scale)
    {
        Expect.Equal(new Vector3(x, 0, 0), node.localToWorldMatrix.MultiplyPoint3x4(Vector3.zero), "world position");
        Expect.Equal(new Vector3(scale, scale, scale), node.lossyScale, "world scale");
    }

    private static int Count(Action action)
    {
        var compositions = 0;
        PresentationReadInstrumentation.OnRead = kind => { if (kind == PresentationReadKind.WorldMatrix) compositions++; };
        try { action(); }
        finally { PresentationReadInstrumentation.OnRead = null; }
        return compositions;
    }

    private static unsafe void MoveNative(Transform node, float x, float scale)
    {
        var local = new DisunityTransform { x = x, qw = 1, sx = scale, sy = scale, sz = scale };
        DisunityHost.ThrowIfError(NativeBindings.disunity_transform_write(DisunityHost.WorldHandle,
            node.gameObject.RawHandle, &local));
    }

    private static unsafe void ReparentNative(Transform child, Transform parent)
    {
        DisunityAdvance work;
        DisunityHost.ThrowIfError(NativeBindings.disunity_transform_parent(DisunityHost.WorldHandle,
            child.gameObject.RawHandle, parent.gameObject.RawHandle, 0, &work));
        DisunityHost.Drain(work);
    }
}
