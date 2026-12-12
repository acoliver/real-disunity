using Disunity.Hosting;
using Disunity.Native;
using UnityEngine;

/// <summary>One UI draw as the presentation hands it to a host: its metadata record and its quad.</summary>
internal sealed class MenuDraw(DisunityUiDraw meta, DisunityQuad quad)
{
    internal DisunityUiDraw Meta { get; } = meta;
    internal DisunityQuad Quad { get; } = quad;

    /// <summary>A draw the game's own material makes, as a distance-field text label does.</summary>
    internal bool IsLabel => Meta.material != 0;

    internal float Width => MathF.Abs(Quad.p2_x - Quad.p0_x);
    internal float Height => MathF.Abs(Quad.p2_y - Quad.p0_y);
    internal float Alpha => Quad.a;
    internal (int Layer, int Order) SortKey => (Quad.sorting_layer, Quad.sorting_order);
}

/// <summary>The synthetic menu a button label test builds: an overlay canvas, a button with a plain background and a
/// label that submits a quad with a game material and an alpha atlas, the way a distance-field text graphic does.
/// Nothing here comes from a game's files.</summary>
internal static class MenuLabelScene
{
    internal const string TextShaderName = "TextMeshPro/Distance Field";
    internal static readonly Vector2 ButtonSize = new(150f, 45f);

    /// <summary>The material and atlas every label of a test shares.</summary>
    internal sealed record TextLook(Material Material, Texture2D Atlas);

    internal static TextLook NewTextLook()
    {
        var shader = DisunityHost.DeclareShader(TextShaderName, new ShaderDeclaration(3000, 1, 1, ["Pass"]), _ => { }, "shaders.bundle", 21);
        var material = new Material(shader);
        material.SetFloat("_GradientScale", 8f);
        material.SetFloat("_ColorMask", 15f);
        return new TextLook(material, new Texture2D(64, 64, TextureFormat.Alpha8, false));
    }

    internal static GameObject Node(string name, Transform? parent)
    {
        var node = DisunityHost.CreateGameObject();
        node.name = name;
        node.AddComponent<RectTransform>();
        if (parent != null) node.transform.SetParent(parent, false);
        return node;
    }

    internal static RectTransform Rect(GameObject node) => (RectTransform)node.transform;

    /// <summary>An overlay canvas with the given sorting order, and the camera a frame needs.</summary>
    internal static GameObject Overlay(int order)
    {
        DisunityHost.CreateGameObject().AddComponent<Camera>();
        var node = Node("Canvas", null);
        var canvas = node.AddComponent<Canvas>();
        canvas.renderMode = RenderMode.ScreenSpaceOverlay;
        canvas.sortingOrder = order;
        return node;
    }

    /// <summary>A button of the given size at the middle of its parent, with no layout of its own.</summary>
    internal static GameObject Button(Transform parent, Vector2 size)
    {
        var node = Node("Button", parent);
        var rect = Rect(node);
        rect.anchorMin = rect.anchorMax = new Vector2(0.5f, 0.5f);
        rect.sizeDelta = size;
        return node;
    }

    /// <summary>A label child that fills its button: anchors 0,0 to 1,1 and no size delta.</summary>
    internal static GameObject StretchedChild(Transform parent, string name)
    {
        var node = Node(name, parent);
        var rect = Rect(node);
        rect.anchorMin = Vector2.zero;
        rect.anchorMax = Vector2.one;
        rect.sizeDelta = Vector2.zero;
        return node;
    }

    internal static Mesh QuadMesh(Vector2 size, bool gradient)
    {
        var mesh = new Mesh();
        var half = size / 2f;
        mesh.vertices = [new Vector3(-half.x, -half.y, 0), new Vector3(-half.x, half.y, 0), new Vector3(half.x, half.y, 0), new Vector3(half.x, -half.y, 0)];
        mesh.uv = [new Vector2(0, 0), new Vector2(0, 1), new Vector2(1, 1), new Vector2(1, 0)];
        mesh.triangles = [0, 1, 2, 2, 3, 0];
        if (gradient)
            mesh.colors = [new Color(1f, 1f, 1f, 1f), new Color(0.9f, 0.9f, 0.9f, 1f), new Color(0.8f, 0.8f, 0.8f, 1f), new Color(0.9f, 0.9f, 0.9f, 1f)];
        return mesh;
    }

    /// <summary>The graphic of a button's background: a quad of the given size and no material.</summary>
    internal static CanvasRenderer Background(GameObject node, Vector2 size)
    {
        var renderer = node.AddComponent<CanvasRenderer>();
        renderer.SetMesh(QuadMesh(size, false));
        return renderer;
    }

    /// <summary>The graphic of a label: a quad with a vertex colour gradient, the shared game material and its atlas.</summary>
    internal static CanvasRenderer Label(GameObject node, TextLook look, Vector2 size)
    {
        var renderer = node.AddComponent<CanvasRenderer>();
        renderer.SetMesh(QuadMesh(size, true));
        renderer.SetMaterial(look.Material, look.Atlas);
        return renderer;
    }

    /// <summary>The UI draws of a frame of an 800 by 600 viewport, in the order the presentation lists them.</summary>
    internal static unsafe List<MenuDraw> Draws()
    {
        var world = DisunityHost.WorldHandle;
        var header = new DisunityPresentation();
        DisunityHost.ThrowIfError(NativeBindings.disunity_presentation_prepare(world, 800, 600, 18, &header));
        uint count, textures;
        DisunityHost.ThrowIfError(NativeBindings.disunity_presentation_ui_count(world, &count, &textures));
        var found = new List<MenuDraw>();
        for (uint index = 0; index < count; index++)
        {
            var meta = new DisunityUiDraw();
            var quad = new DisunityQuad();
            DisunityHost.ThrowIfError(NativeBindings.disunity_presentation_ui_draw(world, index, &meta, &quad));
            found.Add(new MenuDraw(meta, quad));
        }
        return found;
    }

    /// <summary>The single label draw, failing with the draws that exist when there is not exactly one.</summary>
    internal static MenuDraw OneLabel(string when)
    {
        var draws = Draws();
        var labels = draws.Where(draw => draw.IsLabel).ToArray();
        GraphicsTestSupport.Ensure(labels.Length == 1, $"{when}: expected one label draw, found {labels.Length} of {Describe(draws)}");
        return labels[0];
    }

    internal static MenuDraw OneBackground(string when)
    {
        var draws = Draws();
        var backgrounds = draws.Where(draw => !draw.IsLabel).ToArray();
        GraphicsTestSupport.Ensure(backgrounds.Length == 1, $"{when}: expected one button draw, found {backgrounds.Length} of {Describe(draws)}");
        return backgrounds[0];
    }

    internal static string Describe(IReadOnlyList<MenuDraw> draws) =>
        draws.Count == 0 ? "no draws" : string.Join("; ", draws.Select(draw =>
            $"{(draw.IsLabel ? "label" : "plain")} {draw.Width}x{draw.Height} a={draw.Alpha} key={draw.SortKey}"));

    /// <summary>Runs each case in a fresh world and reports every case before failing, so one run says which cases hold.</summary>
    internal static void RunCases(string suite, params (string Name, Action Body)[] cases)
    {
        var failures = new List<string>();
        foreach (var (name, body) in cases)
        {
            DisunityHost.LoadWorld();
            try
            {
                body();
                Console.WriteLine($"PASS: {suite} {name}");
            }
            catch (Exception error)
            {
                Console.WriteLine($"FAIL: {suite} {name}: {error.Message}");
                failures.Add($"{name}: {error.Message}");
            }
            finally { DisunityHost.UnloadWorld(); }
        }
        if (failures.Count > 0)
            throw new InvalidOperationException($"{suite}: {failures.Count} of {cases.Length} cases failed: {string.Join(" | ", failures)}");
    }
}
