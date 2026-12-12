using System.Globalization;
using Disunity.Hosting;

namespace UnityEngine;

/// <summary>
/// An opt-in log of the UI state of chosen objects, for finding why a graphic draws nothing in a live run. Set the
/// environment variable <c>DISUNITY_UI_TRACE_OBJECTS</c> to a comma-separated list of GameObject names; a name ending in
/// <c>/*</c> also traces every object with a CanvasRenderer below an object of that name. From the first
/// frame in which an active object has one of those names, each frame for <see cref="FrameCount"/> frames writes one line per
/// matching object to the error stream: its CanvasRenderer colour, alpha, inherited alpha, cull flag, clip state and
/// rectangle, material shader, texture identity and vertex count, its rectangle size, and the sorting layer and order its
/// canvas gives it. With the variable unset the trace costs one empty-list check per frame.
/// </summary>
internal static class UiObjectTrace
{
    internal const string Variable = "DISUNITY_UI_TRACE_OBJECTS";
    internal const int FrameCount = 120;
    internal const string SubtreeSuffix = "/*";

    private static string[] s_names = Parse(Environment.GetEnvironmentVariable(Variable));
    private static Action<string> s_sink = line => Console.Error.WriteLine(line);
    private static int s_framesLeft = -1;
    private static int s_frame;

    internal static string[] Parse(string? list) =>
        (list ?? "").Split(',', StringSplitOptions.RemoveEmptyEntries | StringSplitOptions.TrimEntries);

    /// <summary>Replaces the names and the destination of the lines, and starts counting again.</summary>
    internal static void Use(IReadOnlyList<string> names, Action<string> sink)
    {
        s_names = names.ToArray();
        s_sink = sink;
        s_framesLeft = -1;
        s_frame = 0;
    }

    /// <summary>Called once per frame, after the world advanced.</summary>
    internal static void Frame()
    {
        if (s_names.Length == 0 || s_framesLeft == 0) return;
        var matches = Matches();
        if (s_framesLeft < 0)
        {
            if (matches.Length == 0) return;
            s_framesLeft = FrameCount;
        }
        s_frame++;
        s_framesLeft--;
        foreach (var match in matches) s_sink(Describe(match));
    }

    /// <summary>The active objects with a listed name, plus, for a name ending in <c>/*</c>, every active object with a
    /// CanvasRenderer at or below an object of that name, in instance order.</summary>
    private static GameObject[] Matches()
    {
        var matches = new HashSet<GameObject>();
        foreach (var candidate in Object.FindObjectsByType<GameObject>(FindObjectsSortMode.None))
        {
            if (!candidate) continue;
            if (Array.IndexOf(s_names, candidate.name) >= 0) matches.Add(candidate);
            if (Array.IndexOf(s_names, candidate.name + SubtreeSuffix) < 0) continue;
            foreach (var renderer in candidate.GetComponentsInChildren<CanvasRenderer>()) matches.Add(renderer.gameObject);
        }
        return matches.OrderBy(match => match.GetInstanceID()).ToArray();
    }

    private static string PathOf(GameObject owner)
    {
        var names = new List<string>();
        for (var node = owner.transform; node is not null; node = node.parent) names.Add(node.name);
        names.Reverse();
        return string.Join('/', names);
    }

    private static string Describe(GameObject owner)
    {
        var rect = owner.GetComponent<RectTransform>();
        var size = rect is null ? "none" : FormattableString.Invariant($"({rect.rect.width}, {rect.rect.height})");
        var renderer = owner.GetComponent<CanvasRenderer>();
        var state = renderer is null ? "no CanvasRenderer" : renderer.TraceState();
        return $"[ui-trace] frame {s_frame} '{owner.name}' path={PathOf(owner)} active={owner.activeInHierarchy} rect={size} {state} sorting={EffectiveSorting(owner)}";
    }

    /// <summary>The layer and order of the canvas that sorts this object: the nearest canvas above it that overrides sorting, or
    /// the root canvas.</summary>
    private static string EffectiveSorting(GameObject owner)
    {
        var canvas = owner.GetComponentInParent<Canvas>();
        while (canvas is not null && !canvas.overrideSorting && !canvas.isRootCanvas)
            canvas = canvas.transform.parent?.GetComponentInParent<Canvas>();
        return canvas is null ? "no canvas" : string.Create(CultureInfo.InvariantCulture, $"(layer {canvas.sortingLayerID}, order {canvas.sortingOrder})");
    }
}
