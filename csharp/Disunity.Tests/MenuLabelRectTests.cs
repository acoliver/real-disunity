using Disunity.Hosting;
using UnityEngine;
using static GraphicsTestSupport;
using static MenuLabelScene;
using EngineObject = UnityEngine.Object;

/// <summary>A label that fills a button sees the button's size when a layout gives it one after activation: the
/// dimension message, the rectangle it reads and the quad it submits from <c>willRenderCanvases</c> all use 150 by 45.</summary>
internal static class MenuLabelRectTests
{
    /// <summary>Text that rebuilds its quad from its own rectangle when the canvases are about to render.</summary>
    private sealed class RectProbe : MonoBehaviour
    {
        internal readonly List<Vector2> Dimensions = new();

        private void OnEnable() => Canvas.willRenderCanvases += Rebuild;
        private void OnDisable() => Canvas.willRenderCanvases -= Rebuild;
        private void OnRectTransformDimensionsChange() => Dimensions.Add(((RectTransform)transform).rect.size);

        private void Rebuild() => GetComponent<CanvasRenderer>()!.SetMesh(QuadMesh(((RectTransform)transform).rect.size, true));
    }

    /// <summary>What a layout group does to a child: gives it a size from the parent's anchors.</summary>
    private sealed class LayoutLike : MonoBehaviour
    {
        internal void Apply()
        {
            var rect = (RectTransform)transform;
            rect.SetSizeWithCurrentAnchors(RectTransform.Axis.Horizontal, ButtonSize.x);
            rect.SetSizeWithCurrentAnchors(RectTransform.Axis.Vertical, ButtonSize.y);
        }
    }

    private static GameObject BuildButton(Transform parent, TextLook look)
    {
        var button = Button(parent, Vector2.zero);
        button.AddComponent<LayoutLike>();
        Background(button, Vector2.zero);
        var label = StretchedChild(button.transform, "Text");
        Label(label, look, Vector2.zero);
        label.AddComponent<RectProbe>();
        return button;
    }

    [ManagedTest("MenuLabelRectTests.Run", Library = LibraryUse.Before, InFullRun = true, Order = 278)]
    public static void Run() => RunCases("MenuLabelRectTests",
        ("activate at 0x0, resize, flush once", ActivateThenResize),
        ("activate at 0x0, flush, resize, flush", FlushBetweenActivationAndResize),
        ("clone of an inactive template, activate, resize, flush once", CloneActivateThenResize),
        ("clone of an inactive template, flush, resize, flush", CloneFlushThenResize));

    private static void Check(GameObject button, string when)
    {
        var label = button.transform.GetChild(0).gameObject;
        var probe = label.GetComponent<RectProbe>()!;
        var size = ((RectTransform)label.transform).rect.size;
        Ensure(size == ButtonSize, $"{when}: label.rect.size is {size}, expected {ButtonSize}");
        Ensure(probe.Dimensions.Count > 0 && probe.Dimensions[^1] == ButtonSize,
            $"{when}: the dimension messages saw [{string.Join(", ", probe.Dimensions)}], expected the last to be {ButtonSize}");
        var draws = Draws();
        var drawn = draws.Where(draw => draw.IsLabel).ToArray();
        Ensure(drawn.Length == 1 && MathF.Abs(drawn[0].Width - ButtonSize.x) < 0.01f && MathF.Abs(drawn[0].Height - ButtonSize.y) < 0.01f,
            $"{when}: expected one label quad of {ButtonSize}, found {Describe(draws)}");
    }

    private static void ActivateThenResize()
    {
        var canvas = Overlay(0);
        var button = BuildButton(canvas.transform, NewTextLook());
        button.SetActive(false);
        button.SetActive(true);
        button.GetComponent<LayoutLike>()!.Apply();
        Canvas.ForceUpdateCanvases();
        Check(button, "resized after activation");
    }

    private static void FlushBetweenActivationAndResize()
    {
        var canvas = Overlay(0);
        var button = BuildButton(canvas.transform, NewTextLook());
        Canvas.ForceUpdateCanvases();
        Ensure(((RectTransform)button.transform.GetChild(0)).rect.size == Vector2.zero, "the label is 0x0 while its button is");
        button.GetComponent<LayoutLike>()!.Apply();
        Canvas.ForceUpdateCanvases();
        Check(button, "resized after a first flush");
    }

    private static GameObject Clone(Template template)
    {
        var clone = EngineObject.Instantiate(template.Button, template.Canvas.transform, false);
        clone.name = "Clone";
        return clone;
    }

    private sealed record Template(GameObject Canvas, GameObject Button);

    private static Template InactiveTemplate()
    {
        var canvas = Overlay(0);
        var template = BuildButton(canvas.transform, NewTextLook());
        template.SetActive(false);
        return new Template(canvas, template);
    }

    private static void CloneActivateThenResize()
    {
        var clone = Clone(InactiveTemplate());
        Ensure(!clone.activeSelf, "the clone of an inactive template is inactive");
        clone.SetActive(true);
        clone.GetComponent<LayoutLike>()!.Apply();
        Canvas.ForceUpdateCanvases();
        Check(clone, "cloned, activated, resized");
    }

    private static void CloneFlushThenResize()
    {
        var clone = Clone(InactiveTemplate());
        clone.SetActive(true);
        DisunityHost.Step(0.016f);
        Canvas.ForceUpdateCanvases();
        clone.GetComponent<LayoutLike>()!.Apply();
        Canvas.ForceUpdateCanvases();
        Check(clone, "cloned, activated, flushed, resized");
    }
}
