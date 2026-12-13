using Disunity.Hosting;
using UnityEngine;
using static GraphicsTestSupport;
using static MenuLabelScene;

/// <summary>A button label that a colour tint follows keeps drawing: through the fade to the highlighted colour,
/// the fade to the disabled colour, a parent group's alpha change and an activation after the first frames.</summary>
internal static class MenuLabelDrawTests
{
    private static readonly Color Highlighted = new(1f, 0.937f, 0.749f, 1f);
    private static readonly Color Disabled = new(1f, 0.937f, 0.749f, 0.2f);
    private const float Fade = 0.1f;

    /// <summary>What a button's tint does to its label: white and opaque on enable, then a timed move to a colour.</summary>
    private sealed class TintDriver : MonoBehaviour
    {
        private Color _from, _to;
        private float _elapsed;
        private bool _fading;
        internal bool UseAlphaChannel;

        private void OnEnable()
        {
            var renderer = GetComponent<CanvasRenderer>()!;
            renderer.SetColor(Color.white);
            renderer.SetAlpha(1f);
        }

        internal void FadeTo(Color target)
        {
            _from = GetComponent<CanvasRenderer>()!.GetColor();
            _to = target;
            _elapsed = 0f;
            _fading = true;
        }

        private void Update()
        {
            if (!_fading) return;
            _elapsed += Time.unscaledDeltaTime;
            var blend = Mathf.Clamp01(_elapsed / Fade);
            var renderer = GetComponent<CanvasRenderer>()!;
            var colour = Color.Lerp(_from, _to, blend);
            if (UseAlphaChannel) { renderer.SetColor(new Color(colour.r, colour.g, colour.b, 1f)); renderer.SetAlpha(colour.a); }
            else renderer.SetColor(colour);
            if (blend >= 1f) _fading = false;
        }
    }

    private sealed record Menu(GameObject Canvas, GameObject Button, GameObject Label, TintDriver Driver);

    private static Menu Build(bool activeButton, bool alphaChannel = false)
    {
        var canvas = Overlay(0);
        var button = Button(canvas.transform, ButtonSize);
        button.SetActive(activeButton);
        Background(button, ButtonSize);
        var label = StretchedChild(button.transform, "Text");
        Label(label, NewTextLook(), ButtonSize);
        var driver = label.AddComponent<TintDriver>();
        driver.UseAlphaChannel = alphaChannel;
        return new Menu(canvas, button, label, driver);
    }

    [ManagedTest("MenuLabelDrawTests.Run", Library = LibraryUse.Before, InFullRun = true, Order = 277)]
    public static void Run() => RunCases("MenuLabelDrawTests",
        ("tint fade through colour", () => TintFade(alphaChannel: false)),
        ("tint fade through renderer alpha", () => TintFade(alphaChannel: true)),
        ("parent group alpha rises while the label is active", GroupAlphaRises),
        ("button activated after the first frames", ActivatedLater));

    private static void Flush(string when, Menu menu, float expectedAlpha)
    {
        Canvas.ForceUpdateCanvases();
        var draws = Draws();
        Ensure(draws.Count(draw => draw.IsLabel) == 1 && draws.Count(draw => !draw.IsLabel) == 1,
            $"{when}: expected the label and the button, found {Describe(draws)}");
        var label = draws.Single(draw => draw.IsLabel);
        Ensure(MathF.Abs(label.Alpha - expectedAlpha) < 0.02f, $"{when}: label alpha {label.Alpha}, expected {expectedAlpha}");
        _ = menu;
    }

    private static void TintFade(bool alphaChannel)
    {
        var menu = Build(activeButton: true, alphaChannel);
        Flush("after enable", menu, 1f);
        menu.Driver.FadeTo(Highlighted);
        DisunityHost.Step(0.05f);
        Flush("half way to highlighted", menu, 1f);
        DisunityHost.Step(0.05f);
        Flush("highlighted", menu, 1f);
        menu.Driver.FadeTo(Disabled);
        DisunityHost.Step(0.05f);
        Flush("half way to disabled", menu, 0.6f);
        DisunityHost.Step(0.05f);
        Flush("disabled", menu, 0.2f);
        DisunityHost.Step(0.05f);
        Flush("disabled and settled", menu, 0.2f);
    }

    private static void GroupAlphaRises()
    {
        var menu = Build(activeButton: true);
        var group = menu.Button.AddComponent<CanvasGroup>();
        group.alpha = 0f;
        Canvas.ForceUpdateCanvases();
        Ensure(Draws().Count == 0, "a group at alpha 0 hides the button and its label");
        group.alpha = 1f;
        DisunityHost.Step(0.016f);
        Flush("group alpha 1 with the label already active", menu, 1f);
        group.alpha = 0.5f;
        Flush("group alpha 0.5", menu, 0.5f);
    }

    private static void ActivatedLater()
    {
        var menu = Build(activeButton: false);
        DisunityHost.Step(0.016f);
        DisunityHost.Step(0.016f);
        Ensure(Draws().Count == 0, "an inactive button and its label draw nothing");
        menu.Button.SetActive(true);
        Flush("activated", menu, 1f);
        DisunityHost.Step(0.016f);
        Flush("one frame after activation", menu, 1f);
        menu.Driver.FadeTo(Highlighted);
        DisunityHost.Step(0.05f);
        DisunityHost.Step(0.05f);
        Flush("highlighted after a late activation", menu, 1f);
    }
}
