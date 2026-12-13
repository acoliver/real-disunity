using Disunity.Hosting;
using UnityEngine;
using static GraphicsTestSupport;
using static MenuLabelScene;

/// <summary>The opt-in object trace (DISUNITY_UI_TRACE_OBJECTS) reports the UI state of the named objects for 120 frames
/// after the first match, and nothing without names.</summary>
internal static class MenuLabelTraceTests
{
    [ManagedTest("MenuLabelTraceTests.Run", Library = LibraryUse.Before, InFullRun = true, Order = 281)]
    public static void Run() => RunCases("MenuLabelTraceTests",
        ("the variable is a comma-separated list of names", ParsesNames),
        ("120 frames after the first match, one line per named object", TracesAfterTheFirstMatch),
        ("no names, no lines", NoNamesNoLines),
        ("a name ending in /* traces every CanvasRenderer under that object, with its path", TracesDescendants));

    private static void ParsesNames() =>
        Ensure(UiObjectTrace.Parse(" Text, Title ,,").SequenceEqual(["Text", "Title"]), "names are trimmed and empty entries dropped");

    private static (GameObject Label, CanvasRenderer Renderer) BuildMenu()
    {
        var canvas = Overlay(100);
        var button = Button(canvas.transform, ButtonSize);
        button.AddComponent<CanvasGroup>().alpha = 0.5f;
        Background(button, ButtonSize);
        var label = StretchedChild(button.transform, "Text");
        return (label, Label(label, NewTextLook(), ButtonSize));
    }

    private static void TracesAfterTheFirstMatch()
    {
        var lines = new List<string>();
        UiObjectTrace.Use(["Text"], lines.Add);
        try
        {
            DisunityHost.Step(0.016f);
            Ensure(lines.Count == 0, $"nothing is logged before an object has a listed name: {lines.Count} lines");
            var (_, renderer) = BuildMenu();
            for (var frame = 0; frame < 130; frame++) DisunityHost.Step(0.016f);
            Ensure(lines.Count == UiObjectTrace.FrameCount, $"{lines.Count} lines for {UiObjectTrace.FrameCount} frames");
            var first = lines[0];
            foreach (var part in new[] { "frame 1 'Text'", "rect=(150, 45)", "color=(1, 1, 1, 1)", "alpha=1", "inheritedAlpha=0.5", "cull=False",
                         "clip=off", "shader=TextMeshPro/Distance Field", "vertices=4", "sorting=(layer 0, order 100)" })
                Ensure(first.Contains(part), $"the line lacks '{part}': {first}");
            Ensure(lines[^1].Contains("frame 120 "), $"the last line is not frame 120: {lines[^1]}");
            lines.Clear();
            renderer.EnableRectClipping(new Rect(0, 0, 150, 45));
            DisunityHost.Step(0.016f);
            Ensure(lines.Count == 0, "the trace stays off after its 120 frames");
            UiObjectTrace.Use(["Text"], lines.Add);
            DisunityHost.Step(0.016f);
            Ensure(lines.Count == 1 && lines[0].Contains("clip=on (0, 0, 150, 45)"), $"a clip is reported: {string.Join("|", lines)}");
        }
        finally { UiObjectTrace.Use([], _ => { }); }
    }

    private static void NoNamesNoLines()
    {
        var lines = new List<string>();
        UiObjectTrace.Use([], lines.Add);
        BuildMenu();
        for (var frame = 0; frame < 5; frame++) DisunityHost.Step(0.016f);
        Ensure(lines.Count == 0, "no names listed, so nothing is logged");
    }

    private static void TracesDescendants()
    {
        var lines = new List<string>();
        UiObjectTrace.Use(["Button/*"], lines.Add);
        try
        {
            BuildMenu();
            DisunityHost.Step(0.016f);
            Ensure(lines.Count == 2, $"the button background and its label: {string.Join("|", lines)}");
            Ensure(lines.Any(line => line.Contains("path=Canvas/Button ") && line.Contains("'Button'")),
                $"the button's own renderer is traced with its path: {string.Join("|", lines)}");
            Ensure(lines.Any(line => line.Contains("path=Canvas/Button/Text ") && line.Contains("shader=TextMeshPro/Distance Field")),
                $"the unnamed-by-the-list label is traced with its path: {string.Join("|", lines)}");
        }
        finally { UiObjectTrace.Use([], _ => { }); }
    }
}
