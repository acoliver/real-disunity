using System.Collections;
using Disunity.Hosting;
using UnityEngine;
using UnityEngine.SceneManagement;

/// <summary>Loading another scene of the build at run time: the build list, load by name, path and index, what a
/// Single load destroys and keeps, the events, and the asynchronous operation.</summary>
internal static class SceneSwitchTests
{
    private static readonly List<string> Log = new();

    private sealed class Probe : MonoBehaviour
    {
        private void Awake() => Log.Add($"Awake:{name}");
        private void OnEnable() => Log.Add($"OnEnable:{name}");
        private void Start() => Log.Add($"Start:{name}");
        private void OnDisable() => Log.Add($"OnDisable:{name}");
        private void OnDestroy() => Log.Add($"OnDestroy:{name}");
    }

    /// <summary>A DontDestroyOnLoad object that reports its own OnDestroy.</summary>
    private sealed class Persistent : MonoBehaviour
    {
        private void Awake() => DontDestroyOnLoad(gameObject);
        private void OnDestroy() => Log.Add($"OnDestroy:{name}");
    }

    /// <summary>A DontDestroyOnLoad object whose Update and cleanup messages all log.</summary>
    private sealed class Ticker : MonoBehaviour
    {
        private void Awake() => DontDestroyOnLoad(gameObject);
        private void Update() => Log.Add($"Update:{name}");
        private void OnDisable() => Log.Add($"OnDisable:{name}");
        private void OnDestroy() => Log.Add($"OnDestroy:{name}");
    }

    /// <summary>A DontDestroyOnLoad object whose Update reads the rectangle of a scene object, as a game's tooltip does,
    /// and fails once that object is destroyed.</summary>
    private sealed class Tooltip : MonoBehaviour
    {
        public static RectTransform? Panel;
        private void Awake() => DontDestroyOnLoad(gameObject);
        private void Update()
        {
            if (Panel == null) throw new NullReferenceException("the panel is destroyed");
            _ = Panel.rect;
        }
    }

    private sealed class Unloadable : MonoBehaviour
    {
        public Unloadable() => throw new TypeLoadException("Could not load type 'Missing' from assembly 'Engine'.");
    }

    private sealed class Failing : MonoBehaviour
    {
        public Failing() => throw new InvalidOperationException("outer", new ArgumentException("inner"));
    }

    private sealed class Holder : MonoBehaviour
    {
        public MonoBehaviour? Held = null;
        public Camera? Place = null;
    }

    private sealed class Keeper : MonoBehaviour
    {
        private void Awake() => DontDestroyOnLoad(gameObject);
        private void Update() => Log.Add("Update:Keeper");
        public IEnumerator Wait(AsyncOperation operation)
        {
            yield return operation;
            Log.Add($"resumed:{SceneManager.GetActiveScene().name}");
        }
    }

    private static string Script(string type) =>
        "{\"type\":\"Script\",\"class\":\"SceneSwitchTests/" + type + "\",\"assembly\":\"" + typeof(SceneSwitchTests).Assembly.GetName().Name + "\",\"enabled\":true,\"fields\":{}}";

    private static string Object((string Name, string Script) value) =>
        "{\"name\":\"" + value.Name + "\",\"tag\":\"Untagged\",\"layer\":0,\"active\":true,\"parent\":null,\"template\":false,"
        + "\"position\":[0,0,0],\"rotation\":[0,0,0,1],\"scale\":[1,1,1],\"rect\":null,\"components\":[" + Script(value.Script) + "]}";

    private static string Plan(string scene, params (string Name, string Script)[] objects) =>
        "{\"scene\":\"" + scene + "\",\"assets\":[],\"sprites\":[],\"textures\":[],\"fonts\":[],\"axes\":[],\"differences\":[],\"objects\":["
        + string.Join(",", objects.Select(Object)) + "]}";

    private static readonly SceneLoadOptions Options = new(typeof(SceneSwitchTests).Assembly, _ => [])
    {
        Assemblies = _ => typeof(SceneSwitchTests).Assembly,
    };

    private static readonly BuildScene[] Build =
    [
        new("First", "Assets/Scenes/First.unity", () => Plan("level0", ("OldA", "Probe"), ("Keeper", "Keeper"))),
        new("Second", "Assets/Scenes/Second.unity", () => Plan("level1", ("NewB", "Probe"))),
        new("Broken", "Assets/Scenes/Broken.unity", null, "object 3 does not decode"),
    ];

    /// <summary>Loads the build's first scene in a fresh world, runs <paramref name="body"/>, and unloads the world.</summary>
    private static void InWorld(Action body)
    {
        Log.Clear();
        DisunityHost.LoadWorld();
        try
        {
            DisunityHost.SetBuildScenes(Build, Options);
            using var first = DisunityHost.LoadScene(Build[0].ReadPlan!(), Options);
            DisunityHost.Step(0.01f);
            Log.Clear();
            body();
        }
        finally
        {
            DisunityHost.UnloadWorld();
            SceneManager.ClearHandlers();
        }
    }

    [ManagedTest("SceneSwitchTests.Run", Library = LibraryUse.Before, InFullRun = true, Order = 230)]

    public static void Run()
    {
        TheBuildListNamesTheScenes();
        ASingleLoadHappensAtTheNextFrame();
        ASingleLoadKeepsDontDestroyOnLoadRoots();
        EventsComeInOrder();
        ScenesAreFoundByNamePathAndIndex();
        UnknownAndBrokenLoadsThrow();
        AsyncLoadReportsProgressAndCompletion();
        AHeldAsyncLoadWaitsForActivation();
        ACoroutineResumesAfterTheLoad();
        AProjectRunHoldsOneScene();
        UnloadingTheWorldDestroysSceneObjectsBeforePersistentOnes();
        Console.WriteLine("PASS: unloading the world destroys the loaded scenes' objects before the DontDestroyOnLoad ones");
        UnloadingTheWorldRunsNoUpdate();
        Console.WriteLine("PASS: unloading the world runs the cleanup messages of every object and no Update");
        UnloadingTheWorldSurvivesAPersistentScriptThatReadsADestroyedSceneObject();
        Console.WriteLine("PASS: a persistent script that reads a destroyed scene object no longer makes the unload fail");
        Console.WriteLine("PASS: loading build scenes at run time by name, path and index, Single load, DontDestroyOnLoad, events and LoadSceneAsync");
        AnAdditiveLoadAddsAScene();
        SetActiveSceneMovesNewObjects();
        ASingleLoadUnloadsEveryScene();
        Console.WriteLine("PASS: Additive loads add a scene beside the active one; SetActiveScene and a later Single load");
        AnUnloadableScriptIsLeftOff();
        AFieldOfABaseScriptTypeHoldsALeftOffScriptAsNull();
        Console.WriteLine("PASS: a script whose class cannot load is left off its object and the scene still loads");
        AFailedScriptNamesItsCause();
        Console.WriteLine("PASS: a scene load error names the script's exception and each inner exception");
    }

    /// <summary>The persistent object and its script come first, so a teardown in creation order would destroy it first.</summary>
    private static void UnloadingTheWorldDestroysSceneObjectsBeforePersistentOnes()
    {
        Log.Clear();
        DisunityHost.LoadWorld();
        try
        {
            DisunityHost.SetBuildScenes(Build, Options);
            using var scene = DisunityHost.LoadScene(Plan("level0", ("Keeper", "Persistent"), ("OldA", "Probe")), Options);
            DisunityHost.Step(0.01f);
            Log.Clear();
        }
        finally
        {
            DisunityHost.UnloadWorld();
            SceneManager.ClearHandlers();
        }
        var destroyed = Log.Where(entry => entry.StartsWith("OnDestroy:")).ToArray();
        Expect.Equal("OnDestroy:OldA,OnDestroy:Keeper", string.Join(",", destroyed),
            "the scene object is destroyed before the DontDestroyOnLoad object");
    }

    private static void UnloadingTheWorldRunsNoUpdate()
    {
        Log.Clear();
        DisunityHost.LoadWorld();
        try
        {
            DisunityHost.SetBuildScenes(Build, Options);
            using var scene = DisunityHost.LoadScene(Plan("level0", ("Ticker", "Ticker"), ("OldA", "Probe")), Options);
            DisunityHost.Step(0.01f);
            Expect.That(Log.Contains("Update:Ticker"), "the persistent script updates while the world runs");
            Log.Clear();
        }
        finally
        {
            DisunityHost.UnloadWorld();
            SceneManager.ClearHandlers();
        }
        Expect.That(Log.Contains("OnDisable:OldA") && Log.Contains("OnDestroy:OldA"), "the scene object is cleaned up: " + string.Join(",", Log));
        Expect.That(Log.Contains("OnDisable:Ticker") && Log.Contains("OnDestroy:Ticker"), "the persistent object is cleaned up: " + string.Join(",", Log));
        Expect.That(!Log.Any(entry => entry.StartsWith("Update:")), "no Update runs while unloading: " + string.Join(",", Log));
    }

    private static void UnloadingTheWorldSurvivesAPersistentScriptThatReadsADestroyedSceneObject()
    {
        Log.Clear();
        DisunityHost.LoadWorld();
        try
        {
            DisunityHost.SetBuildScenes(Build, Options);
            using (DisunityHost.LoadScene(Plan("level0", ("Tip", "Tooltip"), ("OldA", "Probe")), Options))
            {
                var canvas = DisunityHost.CreateGameObject();
                canvas.AddComponent<RectTransform>();
                canvas.AddComponent<Canvas>().renderMode = RenderMode.ScreenSpaceOverlay;
                var panel = DisunityHost.CreateGameObject().AddComponent<RectTransform>();
                panel.SetParent(canvas.GetComponent<RectTransform>(), false);
                Tooltip.Panel = panel;
                DisunityHost.Step(0.01f);
                Log.Clear();
            }
            DisunityHost.UnloadWorld();
        }
        finally
        {
            Tooltip.Panel = null;
            DisunityHost.UnloadWorld();
            SceneManager.ClearHandlers();
        }
        Expect.That(Log.Contains("OnDestroy:OldA"), "the scene object was cleaned up: " + string.Join(",", Log));
    }

    private static void TheBuildListNamesTheScenes() => InWorld(() =>
    {
        Expect.Equal(3, SceneManager.sceneCountInBuildSettings, "sceneCountInBuildSettings");
        var scene = SceneManager.GetActiveScene();
        Expect.Equal("First", scene.name, "Scene.name");
        Expect.Equal("Assets/Scenes/First.unity", scene.path, "Scene.path");
        Expect.Equal(0, scene.buildIndex, "Scene.buildIndex");
        Expect.Equal("Assets/Scenes/Second.unity", SceneUtility.GetScenePathByBuildIndex(1), "GetScenePathByBuildIndex");
        Expect.Equal(1, SceneUtility.GetBuildIndexByScenePath("Assets/Scenes/Second.unity"), "GetBuildIndexByScenePath");
        Expect.Equal(-1, SceneUtility.GetBuildIndexByScenePath("Assets/Scenes/Nope.unity"), "an unlisted path has no index");
        Expect.Equal("", SceneUtility.GetScenePathByBuildIndex(9), "an index outside the build has no path");
    });

    private static void ASingleLoadHappensAtTheNextFrame() => InWorld(() =>
    {
        SceneManager.LoadScene("Second");
        Expect.Equal("First", SceneManager.GetActiveScene().name, "the old scene stays until the next frame");
        Expect.That(GameObject.Find("OldA") != null && GameObject.Find("NewB") == null, "nothing changed yet");
        DisunityHost.Step(0.01f);
        var scene = SceneManager.GetActiveScene();
        Expect.Equal("Second", scene.name, "the new scene is active after the frame");
        Expect.Equal(1, scene.buildIndex, "buildIndex of the new scene");
        DisunityHost.Step(0.01f);
        Expect.Sequence(new[] { "NewB" }, scene.GetRootGameObjects().Select(g => g.name), "the new scene's roots");
        Expect.That(GameObject.Find("OldA") == null, "the old root is gone");
        Expect.That(Log.Contains("OnDisable:OldA") && Log.Contains("OnDestroy:OldA"), "OnDisable and OnDestroy ran for the old root: " + string.Join(",", Log));
        Expect.That(Log.IndexOf("Awake:NewB") >= 0 && Log.IndexOf("OnEnable:NewB") > Log.IndexOf("Awake:NewB") && Log.IndexOf("Start:NewB") > Log.IndexOf("OnEnable:NewB"),
            "Awake, OnEnable and Start ran for the new scene: " + string.Join(",", Log));
        Expect.That(GameObject.Find("NewB")!.scene == scene, "the new object belongs to the new scene");
    });

    private static void ASingleLoadKeepsDontDestroyOnLoadRoots() => InWorld(() =>
    {
        var keeper = GameObject.Find("Keeper")!;
        SceneManager.LoadScene("Second", LoadSceneMode.Single);
        DisunityHost.Step(0.01f);
        DisunityHost.Step(0.01f);
        Expect.That(keeper != null, "the DontDestroyOnLoad root survives");
        Log.Clear();
        DisunityHost.Step(0.01f);
        Expect.That(Log.Contains("Update:Keeper"), "and keeps updating");
        Expect.That(!SceneManager.GetActiveScene().GetRootGameObjects().Contains(keeper), "it is not a root of the new scene");
    });

    private static void EventsComeInOrder() => InWorld(() =>
    {
        var seen = new List<string>();
        SceneManager.sceneUnloaded += scene => seen.Add($"unloaded:{scene.name}");
        SceneManager.sceneLoaded += (scene, mode) => seen.Add($"loaded:{scene.name}:{mode}:{string.Join("+", Log.Where(l => l.StartsWith("Awake")))}");
        SceneManager.activeSceneChanged += (from, to) => seen.Add($"changed:{from.name}>{to.name}");
        SceneManager.LoadScene(1);
        DisunityHost.Step(0.01f);
        Expect.Sequence(new[] { "unloaded:First", "loaded:Second:Single:Awake:NewB", "changed:First>Second" }, seen, "event order");
    });

    private static void ScenesAreFoundByNamePathAndIndex()
    {
        foreach (var key in new[] { "Second", "Assets/Scenes/Second.unity", "Scenes/Second" })
            InWorld(() =>
            {
                SceneManager.LoadScene(key);
                DisunityHost.Step(0.01f);
                Expect.Equal("Second", SceneManager.GetActiveScene().name, $"LoadScene({key})");
            });
        InWorld(() =>
        {
            SceneManager.LoadScene(1);
            DisunityHost.Step(0.01f);
            Expect.Equal("Second", SceneManager.GetActiveScene().name, "LoadScene(1)");
        });
    }

    private static void UnknownAndBrokenLoadsThrow() => InWorld(() =>
    {
        var unknown = Expect.Catch<ArgumentException>(() => SceneManager.LoadScene("Nowhere"), "an unknown name");
        Expect.That(unknown.Message.Contains("Nowhere"), unknown.Message);
        Expect.Throws<ArgumentException>(() => SceneManager.LoadScene(7), "an index outside the build");
        Expect.Throws<ArgumentException>(() => SceneManager.LoadSceneAsync("Nowhere", LoadSceneMode.Single), "an unknown async name");
        var broken = Expect.Catch<InvalidOperationException>(() => SceneManager.LoadScene("Broken"), "a scene that did not plan");
        Expect.That(broken.Message.Contains("Broken") && broken.Message.Contains("object 3 does not decode"), broken.Message);
        Expect.Throws<ArgumentOutOfRangeException>(() => SceneManager.LoadScene("Second", (LoadSceneMode)5), "an undefined load mode");
        Expect.Equal("First", SceneManager.GetActiveScene().name, "a failed request changes nothing");
    });

    private static void AsyncLoadReportsProgressAndCompletion() => InWorld(() =>
    {
        var operation = SceneManager.LoadSceneAsync("Second", LoadSceneMode.Single)!;
        var completed = 0;
        operation.completed += _ => completed++;
        Expect.That(!operation.isDone && operation.progress == 0f, "not done before the frame");
        DisunityHost.Step(0.01f);
        Expect.That(operation.isDone && operation.progress == 1f, "done after the frame");
        Expect.Equal(1, completed, "completed handlers run once");
        Expect.Equal("Second", SceneManager.GetActiveScene().name, "the scene loaded");
    });

    private static void AHeldAsyncLoadWaitsForActivation() => InWorld(() =>
    {
        var operation = SceneManager.LoadSceneAsync("Second", LoadSceneMode.Single)!;
        operation.allowSceneActivation = false;
        DisunityHost.Step(0.01f);
        DisunityHost.Step(0.01f);
        Expect.That(!operation.isDone && operation.progress == 0.9f, $"held at 0.9, was {operation.progress}");
        Expect.Equal("First", SceneManager.GetActiveScene().name, "the scene did not change while held");
        operation.allowSceneActivation = true;
        Expect.Equal("First", SceneManager.GetActiveScene().name, "and not before the next frame");
        DisunityHost.Step(0.01f);
        Expect.That(operation.isDone && SceneManager.GetActiveScene().name == "Second", "released, it loads at the next frame");
    });

    private static void ACoroutineResumesAfterTheLoad() => InWorld(() =>
    {
        var operation = SceneManager.LoadSceneAsync("Second", LoadSceneMode.Single)!;
        GameObject.Find("Keeper")!.GetComponent<Keeper>()!.StartCoroutine(GameObject.Find("Keeper")!.GetComponent<Keeper>()!.Wait(operation));
        Expect.That(!Log.Any(l => l.StartsWith("resumed")), "waiting");
        for (var i = 0; i < 3; i++) DisunityHost.Step(0.01f);
        Expect.Sequence(new[] { "resumed:Second" }, Log.Where(l => l.StartsWith("resumed")), "the coroutine resumes after the load, once");
    });

    private static void AProjectRunHoldsOneScene()
    {
        Log.Clear();
        DisunityHost.LoadWorld();
        try
        {
            using var loaded = DisunityHost.LoadScene(Plan("Main", ("OldA", "Probe")), Options);
            DisunityHost.Step(0.01f);
            Expect.Equal(1, SceneManager.sceneCountInBuildSettings, "a project's build holds its one plan");
            var other = Expect.Catch<ArgumentException>(() => SceneManager.LoadScene("Other"), "another scene in a project");
            Expect.That(other.Message.Contains("Other"), other.Message);
            Expect.Equal("Main", SceneManager.GetActiveScene().name, "the project scene keeps its plan name");
        }
        finally { DisunityHost.UnloadWorld(); }
    }

    private static List<string> Events()
    {
        var events = new List<string>();
        SceneManager.sceneLoaded += (scene, mode) => events.Add($"loaded:{scene.name}:{mode}");
        SceneManager.sceneUnloaded += scene => events.Add($"unloaded:{scene.name}");
        SceneManager.activeSceneChanged += (from, to) => events.Add($"changed:{from.name}>{to.name}");
        return events;
    }

    private static void AnAdditiveLoadAddsAScene() => InWorld(() =>
    {
        var events = Events();
        var operation = SceneManager.LoadSceneAsync("Second", LoadSceneMode.Additive)!;
        Expect.Equal(1, SceneManager.sceneCount, "nothing loads before the frame");
        DisunityHost.Step(0.01f);
        Expect.That(operation.isDone, "the additive load is done after the frame");
        Expect.Equal(2, SceneManager.sceneCount, "two scenes are loaded");
        Expect.Equal("First", SceneManager.GetActiveScene().name, "the active scene stays");
        var second = SceneManager.GetSceneAt(1);
        Expect.That(second.name == "Second" && second.isLoaded, "the second loaded scene is the additive one");
        Expect.Sequence(new[] { "NewB" }, second.GetRootGameObjects().Select(root => root.name), "it owns the roots its load created");
        Expect.Sequence(new[] { "OldA" }, SceneManager.GetActiveScene().GetRootGameObjects().Select(root => root.name), "the active scene keeps its own");
        Expect.Equal(second, GameObject.Find("NewB")!.scene, "an object of the additive scene is in it");
        Expect.Equal("First", new GameObject("Made").scene.name, "an object made at run time joins the active scene");
        Expect.Sequence(new[] { "loaded:Second:Additive" }, events, "only sceneLoaded, with the additive mode");
        Expect.That(Log.Contains("Awake:NewB") && !Log.Contains("OnDestroy:OldA"), "the new scene woke and the old one stayed");
    });

    private static void SetActiveSceneMovesNewObjects() => InWorld(() =>
    {
        SceneManager.LoadScene("Second", LoadSceneMode.Additive);
        DisunityHost.Step(0.01f);
        var events = Events();
        var (first, second) = (SceneManager.GetSceneAt(0), SceneManager.GetSceneAt(1));
        Expect.That(SceneManager.SetActiveScene(second), "a loaded scene can become active");
        Expect.Equal(second, SceneManager.GetActiveScene(), "it is active");
        Expect.Sequence(new[] { "changed:First>Second" }, events, "activeSceneChanged");
        Expect.That(SceneManager.SetActiveScene(second) && events.Count == 1, "activating the active scene raises nothing");
        Expect.Equal(second, new GameObject("Made").scene, "new objects join the new active scene");
        Expect.Equal(first, GameObject.Find("OldA")!.scene, "the old scene keeps its roots");
        Expect.Sequence(new[] { "OldA" }, first.GetRootGameObjects().Select(root => root.name), "and lists them");
    });

    private static void ASingleLoadUnloadsEveryScene() => InWorld(() =>
    {
        SceneManager.LoadScene("Second", LoadSceneMode.Additive);
        DisunityHost.Step(0.01f);
        var events = Events();
        Log.Clear();
        SceneManager.LoadScene("Second");
        DisunityHost.Step(0.01f);
        Expect.Equal(1, SceneManager.sceneCount, "a single load leaves one scene");
        Expect.That(Log.Contains("OnDestroy:OldA") && Log.Contains("OnDestroy:NewB"), "both scenes' roots were destroyed");
        Expect.That(GameObject.Find("Keeper") != null, "a DontDestroyOnLoad root survives");
        Expect.Sequence(new[] { "unloaded:First", "unloaded:Second", "loaded:Second:Single", "changed:First>Second" }, events, "every scene unloads, then the new one loads");
    });

    private static void AnUnloadableScriptIsLeftOff()
    {
        Log.Clear();
        DisunityHost.LoadWorld();
        try
        {
            using var loaded = DisunityHost.LoadScene(Plan("Main", ("Broken", "Unloadable"), ("Fine", "Probe")), Options);
            Expect.That(GameObject.Find("Broken") is { } broken && broken.GetComponent<MonoBehaviour>() == null, "the object loads without the script");
            Expect.That(Log.Contains("Awake:Fine"), "the rest of the scene wakes");
            var difference = loaded.Differences.Single();
            Expect.That(difference.Contains("Unloadable") && difference.Contains("is not built") && difference.Contains("'Missing'"), difference);
        }
        finally { DisunityHost.UnloadWorld(); }
    }

    private static void AFieldOfABaseScriptTypeHoldsALeftOffScriptAsNull()
    {
        DisunityHost.LoadWorld();
        try
        {
            var plan = Plan("Main", ("Broken", "Unloadable"), ("Holder", "Holder"));
            var reference = "{\"$component\":[0,0]}";
            plan = plan.Replace("\"fields\":{}}]}]}", "\"fields\":{\"Held\":" + reference + ",\"Place\":null}}]}]}");
            Expect.That(plan.Contains("\"Held\""), "the plan holds the reference");
            using var loaded = DisunityHost.LoadScene(plan, Options);
            var holder = GameObject.Find("Holder")!.GetComponent<Holder>();
            Expect.That(holder != null && holder.Held == null, "the field binds null");
            Expect.That(loaded.Differences.Any(d => d.Contains("Held") && d.Contains("not built yet")), string.Join(" | ", loaded.Differences));
            var strict = plan.Replace("\"Held\":" + reference + ",\"Place\":null", "\"Held\":null,\"Place\":" + reference);
            var failure = Expect.Catch<SceneLoadException>(() => DisunityHost.LoadScene(strict, Options).Dispose(), "a field that holds no scripts");
            Expect.That(failure.Message.Contains("a Camera field references a SceneSwitchTests/Unloadable"), failure.Message);
        }
        finally { DisunityHost.UnloadWorld(); }
    }

    private static void AFailedScriptNamesItsCause()
    {
        DisunityHost.LoadWorld();
        try
        {
            var failure = Expect.Catch<SceneLoadException>(() => DisunityHost.LoadScene(Plan("Main", ("Bad", "Failing")), Options), "a script whose constructor throws");
            Expect.That(failure.Message.Contains("Bad component 0 (Script): InvalidOperationException: outer <- ArgumentException: inner"), failure.Message);
            Expect.That(failure.InnerException is InvalidOperationException, "the cause is the script's exception, not the reflection wrapper");
            Expect.That(GameObject.Find("Bad") == null, "nothing stays in the world");
        }
        finally { DisunityHost.UnloadWorld(); }
    }
}
