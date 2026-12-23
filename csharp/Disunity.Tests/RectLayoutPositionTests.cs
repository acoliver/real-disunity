using Disunity.Hosting;
using UnityEngine;

/// <summary>A rectangle inside another rectangle is placed by its anchors, pivot and anchored position, so its local
/// position, world position and world corners follow them. A scroll view moves its content through the anchored
/// position and reads where the content went through its world corners; when the two disagree, it keeps moving the
/// content in the same direction every frame, as Old World's court list did.</summary>
internal static class RectLayoutPositionTests
{
    [ManagedTest("RectLayoutPositionTests.Run", Library = LibraryUse.Before, InFullRun = true, Order = 26)]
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
            var anchored = content.anchoredPosition;
            content.localRotation = Quaternion.Euler(0, 0, 10);
            content.localScale = new Vector3(2, 2, 1);
            Same2(anchored, content.anchoredPosition, "setting the rotation or scale keeps the anchored position");
            LoadedRectUsesItsParentSpace();
            Console.WriteLine("PASS: a rectangle's local position, world position and corners follow its anchored position");
        }
        finally { DisunityHost.UnloadWorld(); }
    }

    /// <summary>A loaded rectangle uses anchors under another rectangle and serialized translation under a plain transform.</summary>
    private static void LoadedRectUsesItsParentSpace()
    {
        const string plan = """
            {"scene":"level0","assets":[],"sprites":[],"textures":[],"fonts":[],"axes":[],"differences":[],"objects":[
            {"name":"Overlay","tag":"Untagged","layer":5,"active":true,"parent":null,"template":false,"position":[400,300,0],"rotation":[0,0,0,1],"scale":[1,1,1],
             "rect":{"anchor_min":[0,0],"anchor_max":[0,0],"pivot":[0.5,0.5],"size_delta":[800,600],"anchored_position":[400,300]},"components":[
            {"type":"Canvas","render_mode":"ScreenSpaceOverlay","camera":null,"plane_distance":100,"pixel_perfect":false,"sorting_layer_id":0,"sorting_order":0,"override_sorting":false,"target_display":0}]},
            {"name":"Score","tag":"Untagged","layer":5,"active":true,"parent":0,"template":false,"position":[-999,999,4],"rotation":[0,0,0,1],"scale":[1,1,1],
             "rect":{"anchor_min":[0.5,1],"anchor_max":[0.5,1],"pivot":[0.5,1],"size_delta":[100,30],"anchored_position":[-120,-12]},"components":[]},
            {"name":"Plain","tag":"Untagged","layer":0,"active":true,"parent":null,"template":false,"position":[10,0,0],"rotation":[0,0,0,1],"scale":[1,1,1],"rect":null,"components":[]},
            {"name":"World","tag":"Untagged","layer":0,"active":true,"parent":2,"template":false,"position":[14,6.81,-27],"rotation":[0,0,0,1],"scale":[1,1,1],
             "rect":{"anchor_min":[0.5,0.5],"anchor_max":[0.5,0.5],"pivot":[0.5,0.5],"size_delta":[100,30],"anchored_position":[0,0]},"components":[]}]}
            """;
        using var loaded = DisunityHost.LoadScene(plan, new SceneLoadOptions(typeof(RectLayoutPositionTests).Assembly, _ => []));
        var score = (RectTransform)loaded.Objects[1].transform;
        Same2(new Vector2(-120, -12), score.anchoredPosition, "a loaded rectangle keeps its serialized anchored position");
        Expect.Near(4, score.localPosition.z, "and takes its serialized z");
        Same(new Vector3(24, 6.81f, -27), loaded.Objects[3].transform.position,
            "a rectangle without a rectangle parent keeps serialized local translation");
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
