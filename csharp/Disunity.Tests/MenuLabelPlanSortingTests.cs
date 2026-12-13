using Disunity.Hosting;
using UnityEngine;
using static GraphicsTestSupport;
using static MenuLabelScene;

/// <summary>A nested canvas of a player plan keeps the override sorting its scene authored, so it sorts by its own
/// order instead of its root's.</summary>
internal static class MenuLabelPlanSortingTests
{
    private const string RectJson = """{"anchor_min":[0,0],"anchor_max":[1,1],"pivot":[0.5,0.5],"size_delta":[0,0],"anchored_position":[0,0]}""";

    private static string CanvasJson(int order, bool overrideSorting) =>
        $$"""{"type":"Canvas","render_mode":"ScreenSpaceOverlay","camera":null,"plane_distance":100,"pixel_perfect":false,"sorting_layer_id":0,"sorting_order":{{order}},"override_sorting":{{(overrideSorting ? "true" : "false")}},"target_display":0},{"type":"CanvasRenderer","cull_transparent_mesh":false}""";

    private static string Plan(bool childOverrides) => $$"""
        {"scene":"level0","assets":[],"sprites":[],"textures":[],"fonts":[],"axes":[],"differences":[],"sorting_layers":[{"name":"Default","id":0}],"objects":[
        {"name":"Root","tag":"Untagged","layer":5,"active":true,"parent":null,"template":false,"position":[0,0,0],"rotation":[0,0,0,1],"scale":[1,1,1],"rect":{{RectJson}},"components":[{{CanvasJson(10, false)}}]},
        {"name":"Child","tag":"Untagged","layer":5,"active":true,"parent":0,"template":false,"position":[0,0,0],"rotation":[0,0,0,1],"scale":[1,1,1],"rect":{{RectJson}},"components":[{{CanvasJson(32761, childOverrides)}}]}]}
        """;

    [ManagedTest("MenuLabelPlanSortingTests.Run", Library = LibraryUse.Before, InFullRun = true, Order = 280)]
    public static void Run() => RunCases("MenuLabelPlanSortingTests",
        ("an authored override sorting keeps its own order", () => Loads(overrides: true)),
        ("a nested canvas without override sorts with its root", () => Loads(overrides: false)));

    private static void Loads(bool overrides)
    {
        DisunityHost.CreateGameObject().AddComponent<Camera>();
        using var loaded = DisunityHost.LoadScene(Plan(overrides), new SceneLoadOptions(typeof(MenuLabelPlanSortingTests).Assembly, _ => []));
        var root = loaded.Objects[0];
        var child = loaded.Objects[1];
        var canvas = child.GetComponent<Canvas>()!;
        Ensure(canvas.overrideSorting == overrides, $"the child canvas has overrideSorting {canvas.overrideSorting}, the plan authored {overrides}");
        Ensure(canvas.sortingOrder == 32761, $"the child canvas has sorting order {canvas.sortingOrder}");
        root.GetComponent<CanvasRenderer>()!.SetMesh(QuadMesh(new Vector2(40, 40), false));
        child.GetComponent<CanvasRenderer>()!.SetMesh(QuadMesh(new Vector2(20, 20), false));
        Canvas.ForceUpdateCanvases();
        var orders = Draws().Select(draw => draw.Quad.sorting_order).OrderBy(order => order).ToArray();
        var expected = overrides ? new[] { 10, 32761 } : new[] { 10, 10 };
        Ensure(orders.SequenceEqual(expected), $"the effective sorting orders are [{string.Join(", ", orders)}], expected [{string.Join(", ", expected)}]");
    }
}
