using Disunity.Hosting;
using Disunity.Native;
using UnityEngine;

internal static class SteadyRectDimensionTests
{
    private sealed class Watcher : MonoBehaviour
    {
        internal readonly List<Vector2> Sizes = new();
        private void OnRectTransformDimensionsChange() => Sizes.Add(((RectTransform)transform).rect.size);
    }

    [ManagedTest("SteadyRectDimensionTests.SparseLayout", Library = LibraryUse.Before, InFullRun = true, Order = 25)]
    internal static void SparseLayout()
    {
        DisunityHost.LoadWorld();
        try
        {
            var canvas = Rect(null, 800);
            canvas.gameObject.AddComponent<Canvas>().renderMode = RenderMode.ScreenSpaceOverlay;
            var panels = Enumerable.Range(0, 8).Select(_ => Rect(canvas, 100)).ToArray();
            var leaves = panels.SelectMany(panel => MakePanelLeaves(panel)).ToArray();
            Canvas.ForceUpdateCanvases();
            var counts = Measure(() =>
            {
                // Layout reapplies the same dimensions; only the animated leaf's width actually changes.
                foreach (var panel in panels) panel.sizeDelta = new(100, 10);
                foreach (var leaf in leaves) leaf.sizeDelta = new(20, 10);
                leaves[0].sizeDelta = new(24, 10);
                Canvas.ForceUpdateCanvases();
            });
            Expect.Equal(new Vector2(24, 10), leaves[0].GetComponent<Watcher>()!.Sizes[^1], "animated width is delivered");
            Expect.That(leaves.Skip(1).All(leaf => leaf.GetComponent<Watcher>()!.Sizes.Count == 1), "other widgets stay quiet");
#if DEBUG
            Console.WriteLine($"Sparse layout: {counts.sizes} size checks, {counts.childEnumerations} child enumerations, {counts.native} native extent queries");
            Expect.Equal((1, 0, 1), counts, "one changed leaf takes one size check and no hierarchy traversal");
#endif
        }
        finally { DisunityHost.UnloadWorld(); }
    }

    [ManagedTest("SteadyRectDimensionTests.NativeLayout", Library = LibraryUse.Before, InFullRun = true, Order = 26)]
    internal static void NativeLayout()
    {
        DisunityHost.LoadWorld();
        try
        {
            var first = Rect(null, 100);
            var second = Rect(null, 200);
            var leaf = Rect(first, 0);
            (leaf.anchorMin, leaf.anchorMax) = (Vector2.zero, Vector2.one);
            var watcher = leaf.gameObject.AddComponent<Watcher>();
            Canvas.ForceUpdateCanvases();
            ResizeNative(first, 150);
            Canvas.ForceUpdateCanvases();
            var afterNativeResize = watcher.Sizes[^1].x;
            MoveNative(leaf, second);
            Canvas.ForceUpdateCanvases();
            var afterNativeMove = watcher.Sizes[^1].x;
            second.sizeDelta = new(250, 10);
            Canvas.ForceUpdateCanvases();
            Expect.Equal((150f, 200f, 250f), (afterNativeResize, afterNativeMove, watcher.Sizes[^1].x),
                "native and managed writes update notifications at the next flush in the same frame");
        }
        finally { DisunityHost.UnloadWorld(); }
    }

    private static IEnumerable<RectTransform> MakePanelLeaves(RectTransform panel)
    {
        for (var i = 0; i < 8; i++)
        {
            var wrapper = Rect(panel, 30);
            _ = Rect(wrapper, 5); // Decorative sibling has no listener.
            var leaf = Rect(wrapper, 20);
            leaf.gameObject.AddComponent<Watcher>();
            yield return leaf;
        }
    }

    private static (int sizes, int childEnumerations, int native) Measure(Action action)
    {
        int sizes = 0, childEnumerations = 0, native = 0;
        PresentationReadInstrumentation.OnRead = kind =>
        {
            if (kind == PresentationReadKind.RectListenerSize) sizes++;
            if (kind == PresentationReadKind.ChildEnumeration) childEnumerations++;
            if (kind == PresentationReadKind.UiRect) native++;
        };
        try { action(); }
        finally { PresentationReadInstrumentation.OnRead = null; }
        return (sizes, childEnumerations, native);
    }

    private static RectTransform Rect(RectTransform? parent, float width)
    {
        var rect = new GameObject().AddComponent<RectTransform>();
        if (parent is not null) rect.SetParent(parent, false);
        rect.sizeDelta = new(width, 10);
        return rect;
    }

    private static unsafe void ResizeNative(RectTransform rect, float width)
    {
        var layout = new DisunityRect { size_x = width, size_y = 10, pivot_x = 0.5f, pivot_y = 0.5f };
        DisunityHost.ThrowIfError(NativeBindings.disunity_rect_write(DisunityHost.WorldHandle, rect.Handle, &layout));
    }

    private static unsafe void MoveNative(Transform child, Transform parent)
    {
        DisunityAdvance work;
        DisunityHost.ThrowIfError(NativeBindings.disunity_transform_parent(DisunityHost.WorldHandle,
            child.gameObject.RawHandle, parent.gameObject.RawHandle, 0, &work));
        DisunityHost.Drain(work);
    }
}
