using System.Collections;
using System.Text.Json.Nodes;
using Disunity.Hosting;
using UnityEngine;
using UnityEngine.SceneManagement;
using EngineObject = UnityEngine.Object;

/// <summary>Every destroy path delivers exactly one OnDisable before the OnDestroy of a script that was on an
/// active, enabled object, and no second OnDisable for a script that was already disabled or inactive. A destroy
/// that skips the OnDisable leaves the object in a UI library's registry as a disposed entry: the library
/// registers in OnEnable and unregisters in OnDisable, so Old World's pointer module purged 8, then 62,
/// destroyed Graphics after an autosave. Each case names what it destroys and checks the probe's ordered call
/// list and the registry a registrar keeps.</summary>
internal static class DestroyDisableOrderTests
{
    private static readonly List<string> Calls = new();
    private static readonly List<Probe> Registered = new();

    private sealed class Probe : MonoBehaviour
    {
        private void OnEnable() { Calls.Add(name + ":OnEnable"); Registered.Add(this); }
        private void OnDisable() { Calls.Add(name + ":OnDisable"); Registered.Remove(this); }
        private void OnDestroy() => Calls.Add(name + ":OnDestroy");
        private void Update() { }
    }

    private sealed class Disabler : MonoBehaviour
    {
        public GameObject? Ancestor;
        public GameObject? Victim;
        private void LateUpdate()
        {
            Ancestor!.SetActive(false);
            EngineObject.Destroy(Victim!);
        }
    }

    private sealed class Correlator : MonoBehaviour
    {
        public Action? FromDisable;
        public Action? FromDestroy;
        private void OnDisable() => FromDisable?.Invoke();
        private void OnDestroy() => FromDestroy?.Invoke();
    }

    private sealed class Runner : MonoBehaviour
    {
        public GameObject? Ancestor;
        public GameObject? Victim;
        private void Start() => StartCoroutine(DeactivateThenDestroy());
        private IEnumerator DeactivateThenDestroy()
        {
            yield return null;
            Ancestor!.SetActive(false);
            EngineObject.Destroy(Victim!);
        }
    }

    private sealed class Crate : MonoBehaviour
    {
        private void OnDisable() => Calls.Add(name + ":OnDisable");
        private void OnDestroy() => Calls.Add(name + ":OnDestroy");
        private void Update() { }
    }

    private static readonly SceneLoadOptions Options = new(typeof(DestroyDisableOrderTests).Assembly, _ => [])
    {
        Assemblies = _ => typeof(DestroyDisableOrderTests).Assembly,
    };

    private static readonly BuildScene[] Build =
    [
        new("First", "Assets/Scenes/First.unity", () => Plan("level0", ("OldA", "Probe"))),
        new("Second", "Assets/Scenes/Second.unity", () => Plan("level1", ("NewB", "Probe"))),
    ];

    private static string Script(string type) =>
        "{\"type\":\"Script\",\"class\":\"DestroyDisableOrderTests/" + type + "\",\"assembly\":\"" + typeof(DestroyDisableOrderTests).Assembly.GetName().Name + "\",\"enabled\":true,\"fields\":{}}";

    private static string PlanObject((string Name, string Script) value) =>
        "{\"name\":\"" + value.Name + "\",\"tag\":\"Untagged\",\"layer\":0,\"active\":true,\"parent\":null,\"template\":false,"
        + "\"position\":[0,0,0],\"rotation\":[0,0,0,1],\"scale\":[1,1,1],\"rect\":null,\"components\":[" + Script(value.Script) + "]}";

    private static string Plan(string scene, params (string Name, string Script)[] objects) =>
        "{\"scene\":\"" + scene + "\",\"assets\":[],\"sprites\":[],\"textures\":[],\"fonts\":[],\"axes\":[],\"differences\":[],\"objects\":["
        + string.Join(",", objects.Select(PlanObject)) + "]}";

    [ManagedTest("destroy-disable-order", Library = LibraryUse.Before, InFullRun = true, Order = 273)]
    public static void Run()
    {
        DisunityHost.LoadWorld();
        var failures = new List<string>();
        try
        {
            Check("a: Destroy(component)", failures, ComponentSelf);
            Check("b: Destroy(gameObject)", failures, ObjectSelf);
            Check("c: Destroy(parent), child and grandchild", failures, Descendants);
            Check("d: DestroyImmediate(object)", failures, ImmediateObject);
            Check("d: DestroyImmediate(parent)", failures, ImmediateParent);
            Check("e: root of a hierarchy with a nested Canvas", failures, NestedCanvas);
            Check("f: cascading from another script's OnDisable", failures, () => Cascade(true));
            Check("f: cascading from another script's OnDestroy", failures, () => Cascade(false));
            Check("g: non-additive LoadScene replaces the scene", failures, SceneReload);
            Check("h: parent set inactive then destroyed", failures, InactiveThenDestroy);
            Check("i: enabled=false then destroyed", failures, DisabledThenDestroy);
            Check("j: Destroy in LateUpdate, same frame as an ancestor SetActive(false)", failures, LateUpdateDeactivation);
            Check("j: Destroy from a coroutine, same frame as an ancestor SetActive(false)", failures, CoroutineDeactivation);
        }
        finally { DisunityHost.UnloadWorld(); }
        if (failures.Count != 0) throw new InvalidOperationException(string.Join("\n", failures));
        Console.WriteLine("PASS: every destroy path runs exactly one OnDisable before OnDestroy");
    }

    private static void Check(string name, List<string> failures, Action scenario)
    {
        Reset();
        try
        {
            scenario();
            Console.WriteLine($"CASE PASS: {name}");
        }
        catch (Exception error)
        {
            failures.Add($"{name}: {error.Message}");
            Console.WriteLine($"CASE FAIL: {name}: {error.Message}");
        }
        finally { Reset(); }
    }

    private static void Reset()
    {
        Calls.Clear();
        Registered.Clear();
    }

    private static GameObject Named(string name, Transform? parent = null)
    {
        var value = new GameObject(name);
        if (parent is not null) value.transform.SetParent(parent);
        return value;
    }

    /// <summary>The ordered calls of exactly the objects the case destroyed.</summary>
    private static string[] For(params string[] names) =>
        Calls.Where(call => !call.EndsWith(":OnEnable", StringComparison.Ordinal)
            && (names.Length == 0 || names.Any(n => call.StartsWith(n + ":", StringComparison.Ordinal)))).ToArray();

    private static void ExpectSequence(string what, params string[] expected) =>
        Expect.Sequence(expected, For(), what);

    private static void NoRegistryLeft(string what) =>
        Expect.That(!Registered.Any(probe => !probe), what + ": " + Registered.Count(probe => !probe) + " destroyed entries still registered");

    private static void ComponentSelf()
    {
        var owner = Named("a");
        var probe = owner.AddComponent<Probe>();
        DisunityHost.Step(0.01f);
        EngineObject.Destroy(probe);
        DisunityHost.Step(0.01f);
        ExpectSequence("Destroy(component)", "a:OnDisable", "a:OnDestroy");
        NoRegistryLeft("the destroyed component");
    }

    private static void ObjectSelf()
    {
        var owner = Named("b");
        owner.AddComponent<Probe>();
        DisunityHost.Step(0.01f);
        EngineObject.Destroy(owner);
        DisunityHost.Step(0.01f);
        ExpectSequence("Destroy(gameObject)", "b:OnDisable", "b:OnDestroy");
        NoRegistryLeft("the destroyed object");
    }

    private static void Descendants()
    {
        // OnDisable is delivered in hierarchy order, so both disables precede both destroys.
        var parent = Named("c");
        var child = Named("c-child", parent.transform);
        var grandchild = Named("c-grandchild", child.transform);
        child.AddComponent<Probe>();
        grandchild.AddComponent<Probe>();
        DisunityHost.Step(0.01f);
        EngineObject.Destroy(parent);
        DisunityHost.Step(0.01f);
        Expect.Sequence(["c-child:OnDisable", "c-child:OnDestroy"], For("c-child"), "Destroy(parent), child");
        Expect.Sequence(["c-grandchild:OnDisable", "c-grandchild:OnDestroy"], For("c-grandchild"), "Destroy(parent), grandchild");
        NoRegistryLeft("the destroyed subtree");
    }

    private static void ImmediateObject()
    {
        var owner = Named("d");
        owner.AddComponent<Probe>();
        DisunityHost.Step(0.01f);
        EngineObject.DestroyImmediate(owner);
        ExpectSequence("DestroyImmediate(object)", "d:OnDisable", "d:OnDestroy");
        NoRegistryLeft("the immediately destroyed object");
    }

    private static void ImmediateParent()
    {
        var parent = Named("d-parent");
        var child = Named("d-child", parent.transform);
        child.AddComponent<Probe>();
        DisunityHost.Step(0.01f);
        EngineObject.DestroyImmediate(parent);
        ExpectSequence("DestroyImmediate(parent)", "d-child:OnDisable", "d-child:OnDestroy");
        NoRegistryLeft("the immediately destroyed child");
    }

    private static void NestedCanvas()
    {
        var root = Named("e");
        root.AddComponent<RectTransform>();
        var canvas = root.AddComponent<Canvas>();
        var middle = Named("e-child", root.transform);
        var nested = Named("e-nested", middle.transform);
        nested.AddComponent<RectTransform>();
        nested.AddComponent<Canvas>();
        var leaf = Named("e-leaf", nested.transform);
        leaf.AddComponent<Probe>();
        DisunityHost.Step(0.01f);
        EngineObject.Destroy(root);
        DisunityHost.Step(0.01f);
        ExpectSequence("Destroy(root with a nested Canvas)", "e-leaf:OnDisable", "e-leaf:OnDestroy");
        NoRegistryLeft("the leaf under the nested Canvas");
        Expect.That(!canvas, "the canvas retired");
    }

    private static void Cascade(bool fromDisable)
    {
        var panel = Named("f-panel");
        var correlator = panel.AddComponent<Correlator>();
        var row = Named("f-row");
        row.AddComponent<Probe>();
        if (fromDisable) correlator.FromDisable = () => EngineObject.Destroy(row);
        else correlator.FromDestroy = () => EngineObject.Destroy(row);
        DisunityHost.Step(0.01f);
        Reset();
        EngineObject.Destroy(panel);
        DisunityHost.Step(0.01f);
        ExpectSequence(fromDisable ? "cascade from OnDisable" : "cascade from OnDestroy", "f-row:OnDisable", "f-row:OnDestroy");
        NoRegistryLeft("the row destroyed during cleanup");
    }

    private static void SceneReload()
    {
        DisunityHost.SetBuildScenes(Build, Options);
        DisunityHost.LoadScene(Build[0].ReadPlan!(), Options);
        DisunityHost.Step(0.01f);
        Reset();
        SceneManager.LoadScene("Second");
        DisunityHost.Step(0.01f);
        ExpectSequence("LoadScene Single", "OldA:OnDisable", "OldA:OnDestroy");
        NoRegistryLeft("the replaced scene's script");
        var second = GameObject.Find("NewB");
        Expect.That(second != null, "the new scene loaded");
        EngineObject.Destroy(second!);
        DisunityHost.Step(0.01f);
        NoRegistryLeft("after the new scene's object was destroyed");
        SceneManager.ClearHandlers();
    }

    private static void InactiveThenDestroy()
    {
        var parent = Named("h");
        var child = Named("h-child", parent.transform);
        var probe = child.AddComponent<Probe>();
        DisunityHost.Step(0.01f);
        child.SetActive(false);
        Reset();
        EngineObject.Destroy(parent);
        DisunityHost.Step(0.01f);
        ExpectSequence("inactive child destroyed", "h-child:OnDestroy");
        Expect.That(!probe, "the inactive child retired");
        NoRegistryLeft("the inactive child");
    }

    private static void DisabledThenDestroy()
    {
        var owner = Named("i");
        var probe = owner.AddComponent<Probe>();
        DisunityHost.Step(0.01f);
        probe.enabled = false;
        Reset();
        EngineObject.Destroy(owner);
        DisunityHost.Step(0.01f);
        ExpectSequence("disabled script destroyed: its only OnDisable ran at enabled=false", "i:OnDestroy");
        NoRegistryLeft("the disabled script");
    }

    private static void LateUpdateDeactivation()
    {
        var ancestor = Named("j");
        var mid = Named("j-child", ancestor.transform);
        var leaf = Named("j-leaf", mid.transform);
        leaf.AddComponent<Probe>();
        DisunityHost.Step(0.01f);
        var driver = Named("j-driver").AddComponent<Disabler>();
        driver.Ancestor = ancestor;
        driver.Victim = leaf;
        DisunityHost.Step(0.01f);
                Expect.That(!leaf, "the LateUpdate destroy retired the leaf");
        ExpectSequence("LateUpdate deactivation then destroy", "j-leaf:OnDisable", "j-leaf:OnDestroy");
        Calls.Clear();
        EngineObject.Destroy(ancestor);
        DisunityHost.Step(0.01f);
        ExpectSequence("ancestor destroyed after a LateUpdate deactivation");
        NoRegistryLeft("the subtree deactivated then destroyed");
    }

    private static void CoroutineDeactivation()
    {
        var ancestor = Named("k");
        var leaf = Named("k-leaf", ancestor.transform);
        leaf.AddComponent<Probe>();
        DisunityHost.Step(0.01f);
        var runner = Named("k-runner").AddComponent<Runner>();
        runner.Ancestor = ancestor;
        runner.Victim = leaf;
        DisunityHost.Step(0.01f);
        DisunityHost.Step(0.01f);
        Expect.That(!leaf, "the coroutine destroy retired the leaf");
        ExpectSequence("coroutine deactivation then destroy", "k-leaf:OnDisable", "k-leaf:OnDestroy");
        Calls.Clear();
        EngineObject.Destroy(ancestor);
        DisunityHost.Step(0.01f);
        ExpectSequence("ancestor destroyed after a coroutine deactivation");
        NoRegistryLeft("the coroutine-deactivated subtree");
    }

    private static JsonObject PrefabObject(string name, params JsonNode[] components) => new()
    {
        ["name"] = name, ["tag"] = "Untagged", ["layer"] = 0, ["active"] = true, ["parent"] = null, ["template"] = true,
        ["position"] = new JsonArray(0, 0, 0), ["rotation"] = new JsonArray(0, 0, 0, 1), ["scale"] = new JsonArray(1, 1, 1),
        ["rect"] = null, ["components"] = new JsonArray(components),
    };

    private static JsonObject CrateScript() => new()
    {
        ["type"] = "Script", ["script"] = "", ["class"] = typeof(Crate).FullName!.Replace('+', '/'),
        ["assembly"] = typeof(Crate).Assembly.GetName().Name, ["enabled"] = true, ["fields"] = new JsonObject(),
    };

    private static string WritePrefabPlan(string directory)
    {
        var plan = new JsonObject
        {
            ["scene"] = "Crate",
            ["objects"] = new JsonArray { PrefabObject("crate", CrateScript()) },
            ["assets"] = new JsonArray(), ["sprites"] = new JsonArray(), ["textures"] = new JsonArray(),
            ["fonts"] = new JsonArray(), ["axes"] = new JsonArray(),
        };
        File.WriteAllBytes(Path.Combine(directory, "resources.assets"), "notes"u8.ToArray());
        Directory.CreateDirectory(Path.Combine(directory, "prefabs"));
        File.WriteAllText(Path.Combine(directory, "prefabs", "1.json"), plan.ToJsonString());
        var entries = new JsonArray { new JsonObject { ["path"] = "prefabs/crate", ["class"] = "GameObject", ["asset"] = 1 } };
        var assets = new JsonArray { new JsonObject { ["type"] = "Prefab", ["name"] = "Crate", ["plan"] = "prefabs/1.json" } };
        return PlanHarness.WriteJson(directory, entries, assets);
    }
}
