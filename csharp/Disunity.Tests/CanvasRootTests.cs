using Disunity.Hosting;
using UnityEngine;

/// <summary>The screen-space roots the canvas update drives each frame. Old World keeps hundreds of canvases; the
/// update must not search all of them for roots every frame while nothing about them changes, and must still follow
/// every change that makes a canvas start or stop being a driven root.</summary>
internal static class CanvasRootTests
{
    [ManagedTest("canvas-roots", Library = LibraryUse.Before, InFullRun = true, Order = 283)]
    public static void Run()
    {
        DisunityHost.LoadWorld();
        var restore = (Screen.width, Screen.height);
        try
        {
            DisunityHost.SetScreen(1000, 500, 96f, 60f);
            UnchangedFramesReuseTheRoots();
            Console.WriteLine("PASS: an unchanged canvas hierarchy is searched for screen roots once");
            DrivenRootsFollowEveryChange();
            Console.WriteLine("PASS: the driven screen roots follow activation, enabling, new canvases and reparenting");
        }
        finally
        {
            DisunityHost.SetScreen(restore.width, restore.height, 96f, 60f);
            DisunityHost.UnloadWorld();
        }
    }

    private static void UnchangedFramesReuseTheRoots()
    {
        var roots = new[] { Overlay(), Overlay(), Overlay() };
        for (var i = 0; i < 20; i++) Overlay(roots[i % 3].gameObject);
        Canvas.ForceUpdateCanvases();
        var before = Canvas.ScreenRootScans;
        for (var i = 0; i < 100; i++) Canvas.ForceUpdateCanvases();
        Expect.That(Canvas.ScreenRootScans == before, $"100 unchanged canvas updates searched for roots {Canvas.ScreenRootScans - before} times");
        foreach (var root in roots) Expect.That(Driven(root), "every root is still driven");
    }

    private static void DrivenRootsFollowEveryChange()
    {
        var root = Overlay();
        Expect.That(Driven(root), "a new root is driven");
        root.gameObject.SetActive(false);
        Expect.That(!Driven(root), "an inactive root is not driven");
        root.gameObject.SetActive(true);
        Expect.That(Driven(root), "a reactivated root is driven again");
        root.enabled = false;
        Expect.That(!Driven(root), "a disabled root is not driven");
        root.enabled = true;
        Expect.That(Driven(root), "a re-enabled root is driven again");
        var holder = Overlay();
        root.transform.SetParent(holder.transform, false);
        Expect.That(!Driven(root) && Driven(holder), "a canvas moved under another root stops being driven");
        holder.enabled = false;
        Expect.That(Driven(root), "with the canvas above disabled, the moved canvas is a root again");
        holder.enabled = true;
        root.transform.SetParent(null, false);
        Expect.That(Driven(root), "a canvas moved back to the top is driven again");
        var parent = DisunityHost.CreateGameObject();
        parent.AddComponent<RectTransform>();
        root.transform.SetParent(parent.transform, false);
        var above = parent.AddComponent<Canvas>();
        above.renderMode = RenderMode.ScreenSpaceOverlay;
        Expect.That(!Driven(root) && Driven(above), "a canvas added above takes over as the driven root");
    }

    // Places the root somewhere the update never would, runs the update and reports whether it was put back.
    private static bool Driven(Canvas canvas)
    {
        var rect = (RectTransform)canvas.transform;
        rect.localScale = new Vector3(7f, 7f, 7f);
        Canvas.ForceUpdateCanvases();
        return rect.localScale != new Vector3(7f, 7f, 7f);
    }

    private static Canvas Overlay(GameObject? parent = null)
    {
        var owner = DisunityHost.CreateGameObject();
        owner.AddComponent<RectTransform>();
        var canvas = owner.AddComponent<Canvas>();
        canvas.renderMode = RenderMode.ScreenSpaceOverlay;
        if (parent != null) owner.transform.SetParent(parent.transform, false);
        return canvas;
    }
}
