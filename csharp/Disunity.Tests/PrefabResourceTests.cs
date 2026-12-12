using System.Text.Json.Nodes;
using Disunity.Hosting;
using UnityEngine;
using UnityEngine.SceneManagement;

/// <summary>
/// Prefabs a player's resource plan holds: <c>Resources.Load</c> returns the template root of a
/// prefab, <c>Instantiate</c> clones it into the active scene, a component type answers with the
/// root's component, and a prefab that did not plan throws naming itself.
/// </summary>
internal static class PrefabResourceTests
{
    private static readonly List<string> Log = new();

    public sealed class Crate : MonoBehaviour
    {
        public int hits = -1;
        public Transform? lid = null;
        public TextAsset? notes = null;
        private void Awake() => Log.Add($"awake {name} hits={hits} own-lid={lid?.parent == transform} notes={notes?.name}");
        private void Start() => Log.Add($"start {name}");
    }

    public sealed class Holder : MonoBehaviour
    {
        public GameObject? crate = null;
        public PrefabMarker? marker = null;
        public List<GameObject> crates = [];
        public Transform? ownChild = null;
        public Transform? markedRoot = null;
    }

    public sealed class PrefabMarker : MonoBehaviour
    {
        public int value = -1;
    }

    [ManagedTest("PrefabResourceTests.Run", Library = LibraryUse.Before, InFullRun = true, Order = 79)]

    public static void Run()
    {
        PlanHarness.WithPlan(WritePlan, () =>
        {
            DisunityHost.LoadScene("""{"scene":"main","objects":[],"assets":[],"sprites":[],"textures":[],"fonts":[],"axes":[]}""",
                new SceneLoadOptions(typeof(PrefabResourceTests).Assembly, _ => []));
            try
            {
                LoadReturnsTheTemplateRootOnce();
                InstantiateClonesIntoTheActiveScene();
                InactiveRootsCloneInactive();
                ComponentTypesAnswerWithTheRootsComponent();
                PrefabsReferencePrefabs();
                LoadAllFiltersByFolderAndType();
                FailedPrefabsThrowNamingThemselves();
            }
            finally { Log.Clear(); }
        });
        Console.WriteLine("PASS: resource prefabs load as templates, clone into the active scene and name their failures");
    }

    private static JsonObject Obj(string name, int? parent, bool active, params JsonNode[] components) => new()
    {
        ["name"] = name, ["tag"] = "Untagged", ["layer"] = 0, ["active"] = active, ["parent"] = parent, ["template"] = true,
        ["position"] = new JsonArray(0, 0, 0), ["rotation"] = new JsonArray(0, 0, 0, 1), ["scale"] = new JsonArray(1, 1, 1),
        ["rect"] = null, ["components"] = new JsonArray(components),
    };

    private static JsonObject ScriptComponent(Type type, JsonObject fields) => new()
    {
        ["type"] = "Script", ["script"] = "", ["class"] = type.FullName!.Replace('+', '/'),
        ["assembly"] = type.Assembly.GetName().Name, ["enabled"] = true, ["fields"] = fields,
    };

    private static JsonObject PrefabPlan(string name, params JsonObject[] objects) => new()
    {
        ["scene"] = name, ["objects"] = new JsonArray(objects), ["assets"] = new JsonArray(), ["sprites"] = new JsonArray(),
        ["textures"] = new JsonArray(), ["fonts"] = new JsonArray(), ["axes"] = new JsonArray(),
    };

    private static string WritePlan(string directory)
    {
        var data = Path.Combine(directory, "resources.assets");
        File.WriteAllBytes(data, "notes"u8.ToArray());
        Directory.CreateDirectory(Path.Combine(directory, "prefabs"));
        var crate = ScriptComponent(typeof(Crate), new JsonObject
        {
            ["hits"] = "3", ["lid"] = new JsonObject { ["$transform"] = 1 }, ["notes"] = new JsonObject { ["$asset"] = 0 },
        });
        var holder = ScriptComponent(typeof(Holder), new JsonObject { ["crate"] = new JsonObject { ["$asset"] = 1 } });
        holder["fields"]!["marker"] = new JsonObject { ["$asset"] = 5 };
        holder["fields"]!["crates"] = new JsonArray(new JsonObject { ["$asset"] = 1 }, new JsonObject { ["$asset"] = 5 });
        holder["fields"]!["ownChild"] = new JsonObject { ["$transform"] = 1 };
        holder["fields"]!["markedRoot"] = new JsonObject { ["$asset"] = 5 };
        Save(directory, 1, PrefabPlan("Crate", Obj("Crate", null, true, crate), Obj("Lid", 0, true)));
        Save(directory, 2, PrefabPlan("Dormant", Obj("Dormant", null, false)));
        var marker = ScriptComponent(typeof(PrefabMarker), new JsonObject { ["value"] = "17" });
        Save(directory, 4, PrefabPlan("Holder", Obj("Holder", null, true, holder), Obj("HolderChild", 0, true)));
        Save(directory, 5, PrefabPlan("MarkedCrate", Obj("MarkedCrate", null, true, marker)));
        var assets = new JsonArray
        {
            new JsonObject { ["type"] = "TextAsset", ["name"] = "notes", ["file"] = data, ["offset"] = 0, ["length"] = 5 },
            Prefab("Crate", 1), Prefab("Dormant", 2),
            new JsonObject { ["type"] = "UnplannedPrefab", ["name"] = "Broken", ["error"] = "Broken: script Game:Nope: no layout" },
            Prefab("Holder", 4), Prefab("MarkedCrate", 5),
        };
        var entries = new JsonArray
        {
            Entry("prefabs/crate", "GameObject", 1), Entry("prefabs/dormant", "GameObject", 2),
            Entry("broken/prefab", "GameObject", 3), Entry("prefabs/holder", "GameObject", 4), Entry("text/notes", "TextAsset", 0),
            Entry("prefabs/marked", "GameObject", 5),
        };
        return PlanHarness.WriteJson(directory, entries, assets);
    }

    private static JsonObject Prefab(string name, int index) => new() { ["type"] = "Prefab", ["name"] = name, ["plan"] = $"prefabs/{index}.json" };

    private static JsonObject Entry(string path, string type, int asset) => new() { ["path"] = path, ["class"] = type, ["asset"] = asset };

    private static void Save(string directory, int index, JsonObject plan) =>
        File.WriteAllText(Path.Combine(directory, "prefabs", $"{index}.json"), plan.ToJsonString());

    private static void LoadReturnsTheTemplateRootOnce()
    {
        var prefab = Resources.Load<GameObject>("Prefabs/Crate");
        Require(prefab is { name: "Crate" }, "Load<GameObject> returns the prefab's root");
        Require(ReferenceEquals(Resources.Load("prefabs/crate/"), prefab) && ReferenceEquals(Resources.Load("prefabs/crate", typeof(GameObject)), prefab),
            "every spelling of the load returns the same object");
        Require(!prefab!.activeInHierarchy && !prefab.scene.IsValid(), "a prefab is inactive and belongs to no scene");
        Require(prefab.transform.childCount == 1 && prefab.transform.GetChild(0).name == "Lid", "the prefab keeps its children");
        Require(UnityEngine.Object.FindObjectsByType<Crate>(FindObjectsSortMode.None).Length == 0, "searches skip prefab templates");
        var crate = prefab.GetComponent<Crate>()!;
        Require(crate.hits == 3 && ReferenceEquals(crate.lid, prefab.transform.GetChild(0)) && crate.notes?.text == "notes",
            "the template's fields bind to its own child and to resource assets");
        Require(Log.Count == 0, $"a template never wakes: {string.Join(", ", Log)}");
    }

    private static void InstantiateClonesIntoTheActiveScene()
    {
        var prefab = Resources.Load<GameObject>("prefabs/crate")!;
        var clone = UnityEngine.Object.Instantiate(prefab);
        Require(clone.activeInHierarchy && clone.scene == SceneManager.GetActiveScene(), "the clone is active in the active scene");
        var crate = clone.GetComponent<Crate>()!;
        Require(Log.SequenceEqual(["awake Crate(Clone) hits=3 own-lid=True notes=notes"]), $"the clone wakes: {string.Join(", ", Log)}");
        Require(!ReferenceEquals(crate.lid, prefab.GetComponent<Crate>()!.lid) && ReferenceEquals(crate.lid, clone.transform.GetChild(0)),
            "the clone's field points at the clone's own child");
        DisunityHost.Step(0.02f);
        Require(Log.SequenceEqual(["awake Crate(Clone) hits=3 own-lid=True notes=notes", "start Crate(Clone)"]), $"the clone starts: {string.Join(", ", Log)}");
        Log.Clear();
        Require(!prefab.activeInHierarchy, "instantiating leaves the prefab a template");
    }

    private static void InactiveRootsCloneInactive()
    {
        var clone = UnityEngine.Object.Instantiate(Resources.Load<GameObject>("prefabs/dormant")!);
        Require(!clone.activeSelf && clone.scene == SceneManager.GetActiveScene(), "a prefab whose root is inactive clones inactive, into the active scene");
    }

    private static void ComponentTypesAnswerWithTheRootsComponent()
    {
        var prefab = Resources.Load<GameObject>("prefabs/crate")!;
        Require(ReferenceEquals(Resources.Load<Crate>("prefabs/crate"), prefab.GetComponent<Crate>()), "a component type answers with the root's component");
        Require(Resources.Load<Holder>("prefabs/crate") is null, "a component type the root lacks finds nothing");
        Require(ReferenceEquals(Resources.Load<Transform>("prefabs/crate"), prefab.transform), "Transform answers with the root's transform");
        Require(Resources.Load<TextAsset>("prefabs/crate") is null, "an asset type the prefab is not finds nothing");
    }

    private static void PrefabsReferencePrefabs()
    {
        var template = Resources.Load<GameObject>("prefabs/holder")!;
        var holder = template.GetComponent<Holder>()!;
        var crate = Resources.Load<GameObject>("prefabs/crate");
        var marked = Resources.Load<GameObject>("prefabs/marked");
        Require(ReferenceEquals(holder.crate, crate), "a GameObject field binds the other prefab root");
        Require(crate is { name: "Crate" } && ReferenceEquals(holder.marker, marked!.GetComponent<PrefabMarker>())
            && holder.marker is { value: 17 }, "external references retain the prefab asset and component");
        Require(ReferenceEquals(holder.markedRoot, marked!.transform), "a Transform field naming a prefab binds that prefab's root transform");
        Require(holder.crates.Count == 2 && ReferenceEquals(holder.crates[0], crate) && ReferenceEquals(holder.crates[1], marked),
            "a list binds references to multiple prefab assets");
        Require(ReferenceEquals(holder.ownChild, template.transform.GetChild(0)), "an internal reference binds to its prefab hierarchy");
        var clone = UnityEngine.Object.Instantiate(template);
        var clonedHolder = clone.GetComponent<Holder>()!;
        Require(ReferenceEquals(clonedHolder.crate, crate) && ReferenceEquals(clonedHolder.marker, holder.marker),
            "instantiation keeps external prefab references pointing at their assets");
        Require(clonedHolder.crates.Count == 2 && ReferenceEquals(clonedHolder.crates[0], crate) && ReferenceEquals(clonedHolder.crates[1], marked),
            "instantiation keeps external references in lists");
        Require(ReferenceEquals(clonedHolder.ownChild, clone.transform.GetChild(0)), "instantiation remaps internal references to the clone");
    }

    private static void LoadAllFiltersByFolderAndType()
    {
        var all = Resources.LoadAll<GameObject>("prefabs");
        Require(all.Select(value => value.name).OrderBy(name => name).SequenceEqual(["Crate", "Dormant", "Holder", "MarkedCrate"]), "LoadAll<GameObject> lists the prefabs of a folder");
        Require(Resources.LoadAll<Crate>("prefabs") is [{ name: "Crate" }], "LoadAll of a component type lists the roots that have one");
    }

    private static void FailedPrefabsThrowNamingThemselves()
    {
        foreach (var load in new Action[] { () => Resources.Load<GameObject>("broken/prefab"), () => Resources.LoadAll<GameObject>("broken") })
            try
            {
                load();
                throw new InvalidOperationException("prefabs: a prefab that did not plan loaded");
            }
            catch (InvalidOperationException error) when (error.Message.Contains("Broken", StringComparison.Ordinal)
                && error.Message.Contains("script Game:Nope: no layout", StringComparison.Ordinal)) { }
    }

    private static void Require(bool condition, string message)
    {
        if (!condition) throw new InvalidOperationException($"prefabs: {message}");
    }
}
