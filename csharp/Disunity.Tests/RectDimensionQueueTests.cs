using Disunity.Hosting;
using UnityEngine;

internal static class RectDimensionQueueTests
{
    private sealed class Watcher : MonoBehaviour
    {
        internal readonly List<Vector2> Sizes = new();
        internal Action? Changed;
        private void OnRectTransformDimensionsChange()
        {
            Sizes.Add(((RectTransform)transform).rect.size);
            Changed?.Invoke();
        }
    }

    [ManagedTest("RectDimensionQueueTests.Run", Library = LibraryUse.Before, InFullRun = true, Order = 23)]
    public static void Run()
    {
        DisunityHost.LoadWorld();
        try
        {
            WritesFromTheTwoFlushPoints();
            CallbackWritesBetweenListeners();
            ReparentedAndReenabledListenersCatchUp();
            OneDirtyRectOnlyVisitsItsOwnListeners();
        }
        finally { DisunityHost.UnloadWorld(); }
    }

    private static void WritesFromTheTwoFlushPoints()
    {
        var first = Rect(100).gameObject.AddComponent<Watcher>();
        var second = Rect(200).gameObject.AddComponent<Watcher>();
        Canvas.ForceUpdateCanvases();
        first.Changed = () => ((RectTransform)first.transform).sizeDelta = new(120, 10);
        second.Changed = () => ((RectTransform)second.transform).sizeDelta = new(220, 10);
        int seenAtRender = 0;
        Canvas.WillRenderCanvases render = () =>
        {
            seenAtRender = first.Sizes.Count;
            ((RectTransform)second.transform).sizeDelta = new(210, 10);
        };
        Canvas.willRenderCanvases += render;
        try
        {
            ((RectTransform)first.transform).sizeDelta = new(110, 10);
            Canvas.ForceUpdateCanvases();
        }
        finally { Canvas.willRenderCanvases -= render; }
        Expect.Equal(2, seenAtRender, "initial dirty rect is delivered before willRenderCanvases");
        Expect.Equal(new Vector2(120, 10), first.Sizes[^1], "a first-flush callback write is delivered by the second flush");
        Expect.Equal(new Vector2(210, 10), second.Sizes[^1], "a willRenderCanvases write is delivered by the second flush");
        Canvas.ForceUpdateCanvases();
        Expect.Equal(new Vector2(220, 10), second.Sizes[^1], "a write from the second flush survives to the next flush");
    }

    private static void CallbackWritesBetweenListeners()
    {
        var trigger = Rect(10);
        var earlier = trigger.gameObject.AddComponent<Watcher>();
        var target = Rect(10);
        var first = target.gameObject.AddComponent<Watcher>();
        var second = target.gameObject.AddComponent<Watcher>();
        Canvas.ForceUpdateCanvases();
        earlier.Changed = () => target.sizeDelta = new(30, 10);
        second.Changed = () => target.sizeDelta = new(20, 10);
        trigger.sizeDelta = new(20, 10);
        target.sizeDelta = new(20, 10);
        Canvas.ForceUpdateCanvases();
        var expected = new Vector2[] { new(10, 10), new(30, 10), new(20, 10) };
        Expect.Sequence(expected, first.Sizes, "earlier listener sees the callback write and later restoration");
        Expect.Sequence(expected, second.Sizes, "later listener also sees both sizes in order");
    }

    private static void ReparentedAndReenabledListenersCatchUp()
    {
        var first = Rect(100);
        var second = Rect(200);
        var child = Rect(10);
        child.SetParent(first, false);
        child.anchorMin = Vector2.zero;
        child.anchorMax = Vector2.one;
        child.sizeDelta = Vector2.zero;
        var watcher = child.gameObject.AddComponent<Watcher>();
        Canvas.ForceUpdateCanvases();
        first.gameObject.SetActive(false);
        second.gameObject.SetActive(false);
        child.SetParent(second, false);
        Canvas.ForceUpdateCanvases();
        Expect.Sequence(new[] { new Vector2(100, 10) }, watcher.Sizes, "an inactive moved subtree is silent");
        second.gameObject.SetActive(true);
        Canvas.ForceUpdateCanvases();
        Expect.Sequence(new[] { new Vector2(100, 10), new Vector2(200, 10) }, watcher.Sizes, "activation catches up after a move");
        first.gameObject.SetActive(true);
        child.SetParent(first, false);
        Canvas.ForceUpdateCanvases();
        Expect.Equal(new Vector2(100, 10), watcher.Sizes[^1], "a move between active parents updates the listener");
    }

    private static void OneDirtyRectOnlyVisitsItsOwnListeners()
    {
        var branch = Rect(100);
        var watcher = branch.gameObject.AddComponent<Watcher>();
        var others = Enumerable.Range(0, 32).Select(_ => Rect(10).gameObject.AddComponent<Watcher>()).ToArray();
        Canvas.ForceUpdateCanvases();
        branch.sizeDelta = new(80, 10);
        branch.sizeDelta = new(90, 10);
#if DEBUG
        int visits = 0;
        RectDimensionMessages.OnListenerVisit = () => visits++;
        try { Canvas.ForceUpdateCanvases(); }
        finally { RectDimensionMessages.OnListenerVisit = null; }
        Console.WriteLine($"Rect dimension visits for one dirty rect: {visits}");
        Expect.Equal(1, visits, "only the dirty rect's listener is checked across the two flushes");
#else
        Canvas.ForceUpdateCanvases();
#endif
        Expect.Sequence(new[] { new Vector2(100, 10), new Vector2(90, 10) }, watcher.Sizes, "dirty writes coalesce");
        Expect.That(others.All(other => other.Sizes.Count == 1), "clean listeners receive no extra callback");
    }

    [ManagedTest("RectDimensionQueueTests.ProjectionOnly", Library = LibraryUse.Before, InFullRun = true, Order = 23)]
    internal static void ProjectionOnly()
    {
        DisunityHost.LoadWorld();
        try
        {
            var root = Rect(100);
            var canvas = root.gameObject.AddComponent<Canvas>();
            var camera = new GameObject().AddComponent<Camera>();
            DisunityHost.RenderThroughCamera(canvas, camera, 30);
            var child = Rect(50);
            child.SetParent(root, false);
            var watcher = child.gameObject.AddComponent<Watcher>();
            Canvas.ForceUpdateCanvases();
            var visits = CountVisits(() =>
            {
                camera.projectionMatrix = Matrix4x4.Translate(new Vector3(0.1f, 0, 0)) * camera.projectionMatrix;
                Canvas.ForceUpdateCanvases();
                camera.ResetProjectionMatrix();
                Canvas.ForceUpdateCanvases();
            });
#if DEBUG
            Expect.Equal(0, visits, "projection-only writes do not queue dimension listeners");
#endif
            Expect.Equal(1, watcher.Sizes.Count, "changing a camera projection does not resize its canvas");
            camera.cullingMask = 1;
            Expect.That(!RectDimensionMessages.HasPendingChange, "changing the camera mask leaves the dimension queue clean");
            Canvas.ForceUpdateCanvases();
            Expect.Equal(1, watcher.Sizes.Count, "changing a camera mask does not resize its canvas");
            canvas.sortingOrder = 4;
            canvas.pixelPerfect = true;
            Canvas.ForceUpdateCanvases();
            var logicalSize = child.rect.size;
            var worldSpan = WorldSpan(child);
            camera.orthographicSize *= 2;
            Canvas.ForceUpdateCanvases();
            Expect.Near(2 * worldSpan, WorldSpan(child), "doubling camera size doubles the child's world span");
            Expect.Equal(logicalSize, child.rect.size, "a live orthographic zoom preserves the child's logical size");
            Expect.Equal(1, watcher.Sizes.Count, "a live orthographic zoom does not notify dimension listeners");
            child.sizeDelta = new(75, 10);
            Canvas.ForceUpdateCanvases();
            Expect.Equal(new Vector2(75, 10), watcher.Sizes[^1], "actual size changes still reach the listener");
            Expect.Equal(2, watcher.Sizes.Count, "the next real resize reaches the listener exactly once");
        }
        finally { DisunityHost.UnloadWorld(); }
    }

    private static float WorldSpan(RectTransform rect)
    {
        var corners = new Vector3[4];
        rect.GetWorldCorners(corners);
        return Vector3.Distance(corners[0], corners[3]);
    }

    [ManagedTest("RectDimensionQueueTests.RenderOnlyRetirement", Library = LibraryUse.Before, InFullRun = true, Order = 23)]
    internal static void RenderOnlyRetirement()
    {
        DisunityHost.LoadWorld();
        try
        {
            var rect = Rect(100);
            var watcher = rect.gameObject.AddComponent<Watcher>();
            var stripe = rect.gameObject.RetirementStripe;
            var unrelated = Enumerable.Range(0, 4096).Select(_ => new GameObject())
                .First(owner => owner.RetirementStripe == stripe);
            unrelated.AddComponent<SpriteRenderer>();
            Canvas.ForceUpdateCanvases();
            var before = PresentationReadCache.RectListener(rect.gameObject);
            UnityEngine.Object.Destroy(unrelated);
            Expect.Equal(before, PresentationReadCache.RectListener(rect.gameObject),
                "retiring render-only content must not invalidate the rect sharing its stripe");
            Canvas.ForceUpdateCanvases();
            Expect.Equal(1, watcher.Sizes.Count, "the unrelated rectangle stays the same size");
        }
        finally { DisunityHost.UnloadWorld(); }
    }

    private static int CountVisits(Action action)
    {
        int visits = 0;
#if DEBUG
        RectDimensionMessages.OnListenerVisit = () => visits++;
        try { action(); }
        finally { RectDimensionMessages.OnListenerVisit = null; }
#else
        action();
#endif
        return visits;
    }

    private static RectTransform Rect(float width)
    {
        var rect = new GameObject().AddComponent<RectTransform>();
        rect.sizeDelta = new(width, 10);
        return rect;
    }
}
