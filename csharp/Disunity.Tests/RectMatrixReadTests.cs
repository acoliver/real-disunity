using Disunity.Hosting;
using UnityEngine;

internal static class RectMatrixReadTests
{
    [ManagedTest("RectMatrixReadTests.Run", Library = LibraryUse.Before, InFullRun = true, Order = 24)]
    internal static void Run()
    {
        DisunityHost.LoadWorld();
        try
        {
            var root = new GameObject().AddComponent<RectTransform>();
            root.sizeDelta = new(100, 40);
            root.localScale = new(2, 3, 1);
            var child = new GameObject().AddComponent<RectTransform>();
            child.SetParent(root, false);
            child.anchorMin = child.anchorMax = Vector2.one;
            child.anchoredPosition = new(2, 4);
            var leaf = new GameObject().transform;
            leaf.SetParent(child, false);
            leaf.localPosition = new(1, 2, 3);
            // Attaching the leaf checked the child's ancestors for a cycle, so only the leaf's own new link is still unread.
            AssertPose(leaf, new(106, 78, 3), new(2, 3, 1), 1);
            root.sizeDelta = new(200, 40);
            root.localScale = new(4, 2, 1);
            AssertPose(leaf, new(412, 52, 3), new(4, 2, 1), 0);
        }
        finally { DisunityHost.UnloadWorld(); }
    }

    private static void AssertPose(Transform leaf, Vector3 position, Vector3 scale, int expectedParentReads)
    {
#if DEBUG
        int parents = 0;
        Transform.OnNativeParentQuery = () => parents++;
#endif
        try
        {
            Expect.Equal(position, leaf.localToWorldMatrix.MultiplyPoint3x4(Vector3.zero), "matrix uses the latest anchored position");
            Expect.Equal(scale, leaf.lossyScale, "lossy scale uses the latest ancestor scales");
        }
        finally
        {
#if DEBUG
            Transform.OnNativeParentQuery = null;
#endif
        }
#if DEBUG
        Console.WriteLine($"Parent queries for a matrix and lossy scale: {parents}");
        Expect.Equal(expectedParentReads, parents, "matrix and scale read only uncached parent links");
#endif
    }
}
