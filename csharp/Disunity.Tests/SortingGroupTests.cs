using Disunity.Hosting;
using Disunity.Native;
using UnityEngine;
using UnityEngine.Rendering;

/// <summary>SortingGroup: defaults, the native settings and enabled state, one per object, RequireComponent, parent lookup and cloning.</summary>
internal static class SortingGroupTests
{
    [RequireComponent(typeof(SortingGroup))]
    private sealed class Widget : MonoBehaviour { }

    [ManagedTest("SortingGroupTests.Run", Library = LibraryUse.Before, InFullRun = true, Order = 127)]

    public static void Run()
    {
        DisunityHost.LoadWorld();
        try
        {
            Defaults();
            Console.WriteLine("PASS: a SortingGroup is enabled on the Default layer at order 0 and does not sort at the root");
            Settings();
            Console.WriteLine("PASS: SortingGroup layer, order and sortAtRoot read back as written; the order is stored unclamped");
            LayerNames();
            Console.WriteLine("PASS: SortingGroup layer names accept Default and keep the layer for unregistered names");
            EnabledState();
            Console.WriteLine("PASS: SortingGroup.enabled is native state and follows the object's active state");
            OnePerObject();
            Console.WriteLine("PASS: a second SortingGroup on an object is rejected and the first is kept");
            Required();
            Console.WriteLine("PASS: RequireComponent(typeof(SortingGroup)) adds one group before the script, found from a child");
            Cloning();
            Console.WriteLine("PASS: Instantiate gives the clone its own SortingGroup settings");
            Planned();
            Console.WriteLine("PASS: a planned SortingGroup builds with its enabled state, layer, order and sortAtRoot");
        }
        finally { DisunityHost.UnloadWorld(); }
    }

    /// <summary>Changes each property after a frame was prepared and reads the order of the next frame's quads.</summary>
    [ManagedTest("SortingGroupTests.DrawOrder", Library = LibraryUse.Before, InFullRun = true, Order = 127)]
    public static void DrawOrder()
    {
        DisunityHost.LoadWorld();
        try
        {
            var camera = new GameObject("camera").AddComponent<Camera>();
            camera.orthographic = true;
            camera.orthographicSize = 5;
            var outer = NewGroup();
            outer.sortingOrder = 5;
            var inner = NewGroup();
            inner.sortingOrder = -10;
            inner.transform.SetParent(outer.transform, false);
            var sprite = Sprite.Create(new Texture2D(1, 1, TextureFormat.RGBA32, false), new Rect(0, 0, 1, 1), new Vector2(0.5f, 0.5f), 1);
            NewSprite(sprite, "red", Color.red, 0, outer.transform);
            NewSprite(sprite, "green", Color.green, 20, outer.transform);
            NewSprite(sprite, "blue", Color.blue, 0, inner.transform);
            NewSprite(sprite, "white", Color.white, 10, null);
            Expect.Equal("blue red green white", QuadOrder(), "the first frame");
            outer.sortingOrder = 15;
            Expect.Equal("white blue red green", QuadOrder(), "sortingOrder moves the whole group past the outside sprite");
            inner.sortAtRoot = true;
            Expect.Equal("blue white red green", QuadOrder(), "sortAtRoot takes the inner group out of the outer one");
            outer.enabled = false;
            Expect.Equal("blue red white green", QuadOrder(), "the members of a disabled group sort by their own order");
            outer.enabled = true;
            Expect.Equal("blue white red green", QuadOrder(), "enabling the group groups its members again");
        }
        finally { DisunityHost.UnloadWorld(); }
        Console.WriteLine("PASS: sortingOrder, sortAtRoot and enabled of a SortingGroup reorder the next frame's quads");
    }

    private static void NewSprite(Sprite sprite, string name, Color color, int order, Transform? parent)
    {
        var renderer = new GameObject(name).AddComponent<SpriteRenderer>();
        renderer.sprite = sprite;
        renderer.color = color;
        renderer.sortingOrder = order;
        renderer.transform.position = new Vector3(0, 0, 5);
        if (parent is not null) renderer.transform.SetParent(parent, true);
    }

    /// <summary>The sprites of a newly prepared frame by colour, first drawn first.</summary>
    private static unsafe string QuadOrder()
    {
        var world = DisunityHost.WorldHandle;
        var header = new DisunityPresentation();
        DisunityHost.ThrowIfError(NativeBindings.disunity_presentation_prepare(world, 80, 40, 18, &header));
        var names = new List<string>();
        for (uint index = 0; index < header.quads; index++)
        {
            var quad = new DisunityQuad();
            DisunityHost.ThrowIfError(NativeBindings.disunity_presentation_quad(world, index, &quad));
            names.Add((quad.r > 0.5f, quad.g > 0.5f, quad.b > 0.5f) switch
            {
                (true, false, false) => "red",
                (false, true, false) => "green",
                (false, false, true) => "blue",
                (true, true, true) => "white",
                _ => $"({quad.r}, {quad.g}, {quad.b})",
            });
        }
        return string.Join(' ', names);
    }

    private static SortingGroup NewGroup() => new GameObject("group").AddComponent<SortingGroup>();

    private static void Defaults()
    {
        var group = NewGroup();
        Expect.That(group.enabled && group.isActiveAndEnabled, "enabled by default");
        Expect.Equal(0, group.sortingLayerID, "layer id");
        Expect.Equal("Default", group.sortingLayerName, "layer name");
        Expect.Equal(0, group.sortingOrder, "order");
        Expect.That(!group.sortAtRoot, "sortAtRoot");
        SortingGroup.UpdateAllSortingGroups();
    }

    private static void Settings()
    {
        var group = NewGroup();
        group.sortingOrder = 70000;
        group.sortAtRoot = true;
        group.sortingLayerID = 5;
        Expect.Equal(70000, group.sortingOrder, "order is stored as given");
        Expect.That(group.sortAtRoot, "sortAtRoot written");
        Expect.Equal(5, group.sortingLayerID, "layer id written");
        group.sortingOrder = -3;
        group.sortAtRoot = false;
        Expect.Equal(-3, group.sortingOrder, "order rewritten");
        Expect.That(!group.sortAtRoot, "sortAtRoot cleared");
        Expect.Equal(5, group.sortingLayerID, "an unrelated write keeps the layer");
    }

    private static void LayerNames()
    {
        var group = NewGroup();
        group.sortingLayerID = 4;
        group.sortingLayerName = "Default";
        Expect.Equal(0, group.sortingLayerID, "setting Default sets id 0");
        group.sortingLayerName = "Units";
        Expect.Equal(0, group.sortingLayerID, "an unregistered name keeps the layer");
        group.sortingLayerID = 2;
        Expect.Equal("", group.sortingLayerName, "an unregistered id has no name");
    }

    private static void EnabledState()
    {
        var owner = new GameObject("toggle");
        var group = owner.AddComponent<SortingGroup>();
        group.enabled = false;
        Expect.That(!group.enabled && !group.isActiveAndEnabled, "disabled");
        group.enabled = true;
        owner.SetActive(false);
        Expect.That(group.enabled && !group.isActiveAndEnabled, "enabled but the object is inactive");
    }

    private static void OnePerObject()
    {
        var owner = new GameObject("one");
        var first = owner.AddComponent<SortingGroup>();
        first.sortingOrder = 9;
        try { owner.AddComponent<SortingGroup>(); } catch (Exception) { }
        Expect.Equal(1, owner.GetComponents<SortingGroup>().Length, "one group");
        Expect.Equal(9, owner.GetComponent<SortingGroup>()!.sortingOrder, "the first group is kept");
    }

    private static void Required()
    {
        var owner = new GameObject("widget");
        owner.AddComponent<Widget>();
        Expect.Equal(1, owner.GetComponents<SortingGroup>().Length, "the group was required");
        var child = new GameObject("child");
        child.transform.SetParent(owner.transform, false);
        Expect.That(ReferenceEquals(child.GetComponentInParent<SortingGroup>(), owner.GetComponent<SortingGroup>()), "found from the child");
        Expect.That(new GameObject("alone").GetComponentInParent<SortingGroup>() is null, "no group above a lone object");
        Expect.That(!new GameObject("alone2").GetComponentInParent<SortingGroup>(), "a missing group is falsy");
    }

    private static void Cloning()
    {
        var group = NewGroup();
        group.sortingOrder = 12;
        group.sortAtRoot = true;
        group.enabled = false;
        var clone = UnityEngine.Object.Instantiate(group.gameObject).GetComponent<SortingGroup>()!;
        Expect.That(!ReferenceEquals(group, clone), "a new component");
        Expect.That(clone.sortingOrder == 12 && clone.sortAtRoot && !clone.enabled, "settings copied");
        clone.sortingOrder = 1;
        Expect.Equal(12, group.sortingOrder, "the original is unchanged");
    }

    private const string Plan = """
        {"scene":"level0","assets":[],"sprites":[],"textures":[],"fonts":[],"axes":[],"differences":[],"objects":[
        {"name":"Widget","tag":"Untagged","layer":0,"active":true,"parent":null,"template":false,"position":[0,0,0],"rotation":[0,0,0,1],"scale":[1,1,1],"rect":null,"components":[
        {"type":"SortingGroup","enabled":false,"sorting_layer_id":0,"sorting_order":-12,"sort_at_root":true}]}]}
        """;

    private static void Planned()
    {
        var assembly = typeof(SortingGroupTests).Assembly;
        using var loaded = DisunityHost.LoadScene(Plan, new SceneLoadOptions(assembly, _ => []) { Assemblies = _ => assembly });
        var group = loaded.Objects[0].GetComponent<SortingGroup>()!;
        Expect.That(!group.enabled, "the plan's enabled state");
        Expect.That(group.sortingLayerID == 0 && group.sortingOrder == -12 && group.sortAtRoot, "the plan's layer, order and sortAtRoot");
        Expect.Equal(1, loaded.Objects[0].GetComponents<SortingGroup>().Length, "one group");
    }
}
