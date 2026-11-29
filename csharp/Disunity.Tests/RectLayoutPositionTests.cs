using Disunity.Hosting;
using UnityEngine;

/// <summary>A rectangle inside another rectangle is placed by its anchors, pivot and anchored position, so its local
/// position, world position and world corners follow them. A scroll view moves its content through the anchored
/// position and reads where the content went through its world corners; when the two disagree, it keeps moving the
/// content in the same direction every frame, as Old World's court list did.</summary>
internal static class RectLayoutPositionTests
{
    public static void Run()
    {
        DisunityHost.LoadWorld();
        try
        {
            DisunityHost.SetViewport(800, 600);
            var canvas = DisunityHost.CreateGameObject().AddComponent<RectTransform>();
            canvas.gameObject.AddComponent<Canvas>().renderMode = RenderMode.ScreenSpaceOverlay;
            var viewport = Child(canvas);
            (viewport.anchorMin, viewport.anchorMax, viewport.sizeDelta) = (Vector2.zero, Vector2.one, Vector2.zero);
            var content = Child(viewport);
            (content.anchorMin, content.anchorMax, content.pivot) = (new Vector2(0, 1), Vector2.one, new Vector2(0.5f, 1));
            content.sizeDelta = new Vector2(0, 1000);
            content.anchoredPosition = new Vector2(0, -10);
            Same(new Vector3(0, 290, 0), content.localPosition, "a top-anchored child sits below the parent's top edge");

            var before = Corners(content);
            content.anchoredPosition = new Vector2(0, 40);
            var after = Corners(content);
            Same(before[1] + new Vector3(0, 50, 0), after[1], "moving the anchored position moves the world corners");
            Same(new Vector3(0, 340, 0), content.position - canvas.position, "and the world position");

            content.localPosition = new Vector3(5, 100, 3);
            Same2(new Vector2(5, -200), content.anchoredPosition, "a local position sets the anchored position");
            Expect.Near(3, content.localPosition.z, "and keeps its z");

            viewport.sizeDelta = new Vector2(0, -100);
            Same(new Vector3(5, 50, 3), content.localPosition, "a parent's new size moves an anchored child");

            var holder = Child(canvas);
            holder.anchoredPosition = new Vector2(100, 50);
            var world = content.position;
            content.SetParent(holder, true);
            Same(world, content.position, "reparenting with the world position kept keeps the rectangle in place");
            Console.WriteLine("PASS: a rectangle's local position, world position and corners follow its anchored position");
        }
        finally { DisunityHost.UnloadWorld(); }
    }

    private static RectTransform Child(RectTransform parent)
    {
        var rect = DisunityHost.CreateGameObject().AddComponent<RectTransform>();
        rect.SetParent(parent, false);
        return rect;
    }

    private static Vector3[] Corners(RectTransform rect)
    {
        var corners = new Vector3[4];
        rect.GetWorldCorners(corners);
        return corners;
    }

    private static void Same(Vector3 expected, Vector3 actual, string what) =>
        Expect.That((expected - actual).magnitude < 1e-3f, $"{what}: expected {expected}, got {actual}");

    private static void Same2(Vector2 expected, Vector2 actual, string what) =>
        Expect.That((expected - actual).magnitude < 1e-3f, $"{what}: expected {expected}, got {actual}");
}
