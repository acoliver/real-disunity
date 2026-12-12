using Disunity.Hosting;
using UnityEngine;
using static GraphicsTestSupport;
using static MenuLabelScene;

/// <summary>A label sorts with the button that holds it and a clip rectangle on its own renderer cuts only it.</summary>
internal static class MenuLabelOrderTests
{
    private sealed record Menu(GameObject Button, GameObject Label, CanvasRenderer Background, CanvasRenderer Text);

    private static Menu Build(int rootOrder)
    {
        var canvas = Overlay(rootOrder);
        var button = Button(canvas.transform, ButtonSize);
        var background = Background(button, ButtonSize);
        var label = StretchedChild(button.transform, "Text");
        return new Menu(button, label, background, Label(label, NewTextLook(), ButtonSize));
    }

    private static void NestedCanvas(Menu menu, bool overrideSorting, int order)
    {
        var nested = menu.Label.AddComponent<Canvas>();
        nested.overrideSorting = overrideSorting;
        nested.sortingOrder = order;
    }

    [ManagedTest("MenuLabelOrderTests.Run", Library = LibraryUse.Before, InFullRun = true, Order = 279)]
    public static void Run() => RunCases("MenuLabelOrderTests",
        ("label without a canvas of its own", () => DrawsAfterBackground(menu => { })),
        ("label with a nested canvas that does not override sorting", () => DrawsAfterBackground(menu => NestedCanvas(menu, false, 5))),
        ("label with a nested canvas that overrides sorting to 5 under 100", OverrideBelowRootSortsBehindIt),
        ("label with a nested canvas that overrides sorting above its root", () => DrawsAfterBackground(menu => NestedCanvas(menu, true, 150))),
        ("full rectangle clip", FullClipKeepsTheQuad),
        ("degenerate rectangle clip", DegenerateClipDropsTheQuad),
        ("clip on the button renderer", ButtonClipLeavesTheLabel),
        ("clip disabled again", DisableClipRestoresTheLabel));

    private static void DrawsAfterBackground(Action<Menu> nest)
    {
        var menu = Build(100);
        nest(menu);
        Canvas.ForceUpdateCanvases();
        var draws = Draws();
        var label = draws.Where(draw => draw.IsLabel).ToArray();
        var background = draws.Where(draw => !draw.IsLabel).ToArray();
        Ensure(label.Length == 1 && background.Length == 1, $"expected the label and the button background, found {Describe(draws)}");
        Ensure(draws.IndexOf(label[0]) > draws.IndexOf(background[0]), $"the label is listed before the button background: {Describe(draws)}");
        Ensure(label[0].SortKey.CompareTo(background[0].SortKey) >= 0,
            $"the label's sort key {label[0].SortKey} is below the background's {background[0].SortKey}");
    }

    /// <summary>An overriding canvas sorts by its own order, not its root's: its 5 is below the root's 100, so the label
    /// is listed before the button background and sorts under it, as the canvas setting documents.</summary>
    private static void OverrideBelowRootSortsBehindIt()
    {
        var menu = Build(100);
        NestedCanvas(menu, true, 5);
        Canvas.ForceUpdateCanvases();
        var draws = Draws();
        var label = draws.Single(draw => draw.IsLabel);
        var background = draws.Single(draw => !draw.IsLabel);
        Ensure(label.SortKey == (0, 5) && background.SortKey == (0, 100), $"the keys are {label.SortKey} and {background.SortKey}, expected (0, 5) and (0, 100)");
        Ensure(draws.IndexOf(label) < draws.IndexOf(background), $"the label is not listed before the background: {Describe(draws)}");
    }

    /// <summary>The button's centre moves to (75, 22.5) so the label's quad spans 0,0 to 150,45 in the root canvas.</summary>
    private static Menu BuildAtOrigin()
    {
        var menu = Build(0);
        Rect(menu.Button).anchoredPosition = ButtonSize / 2f;
        Canvas.ForceUpdateCanvases();
        var label = OneLabel("before clipping");
        Ensure(MathF.Abs(label.Width - ButtonSize.x) < 0.01f && MathF.Abs(label.Height - ButtonSize.y) < 0.01f,
            $"the unclipped label is {label.Width}x{label.Height}");
        return menu;
    }

    private static void FullClipKeepsTheQuad()
    {
        var menu = BuildAtOrigin();
        menu.Text.EnableRectClipping(new Rect(0f, 0f, ButtonSize.x, ButtonSize.y));
        Canvas.ForceUpdateCanvases();
        var label = OneLabel("clipped to the label's own rectangle");
        Ensure(MathF.Abs(label.Width - ButtonSize.x) < 0.01f && MathF.Abs(label.Height - ButtonSize.y) < 0.01f,
            $"the label clipped to its own rectangle is {label.Width}x{label.Height}");
    }

    private static void DegenerateClipDropsTheQuad()
    {
        var menu = BuildAtOrigin();
        menu.Text.EnableRectClipping(new Rect(0f, 0f, 0f, 0f));
        Canvas.ForceUpdateCanvases();
        var draws = Draws();
        Ensure(!draws.Any(draw => draw.IsLabel), $"a label clipped to an empty rectangle still draws: {Describe(draws)}");
        Ensure(draws.Any(draw => !draw.IsLabel), "the button background draws while only its label is clipped");
    }

    private static void ButtonClipLeavesTheLabel()
    {
        var menu = BuildAtOrigin();
        menu.Background.EnableRectClipping(new Rect(0f, 0f, 0f, 0f));
        Canvas.ForceUpdateCanvases();
        var draws = Draws();
        var label = draws.Where(draw => draw.IsLabel).ToArray();
        Ensure(label.Length == 1 && MathF.Abs(label[0].Width - ButtonSize.x) < 0.01f,
            $"a clip on the button's renderer changed the label: {Describe(draws)}");
        Ensure(!draws.Any(draw => !draw.IsLabel), "the background clipped to an empty rectangle still draws");
    }

    private static void DisableClipRestoresTheLabel()
    {
        var menu = BuildAtOrigin();
        menu.Text.EnableRectClipping(new Rect(0f, 0f, 0f, 0f));
        Canvas.ForceUpdateCanvases();
        Ensure(!Draws().Any(draw => draw.IsLabel), "the empty clip hides the label");
        menu.Text.DisableRectClipping();
        Canvas.ForceUpdateCanvases();
        var label = OneLabel("after DisableRectClipping");
        Ensure(MathF.Abs(label.Width - ButtonSize.x) < 0.01f, $"the restored label is {label.Width} wide");
    }
}
