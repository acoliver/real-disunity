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

    private static RectTransform Rect(float width)
    {
        var rect = new GameObject().AddComponent<RectTransform>();
        rect.sizeDelta = new(width, 10);
        return rect;
    }
}
