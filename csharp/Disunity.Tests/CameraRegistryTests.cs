using Disunity.Hosting;
using UnityEngine;
using UnityEngine.SceneManagement;
using EngineObject = UnityEngine.Object;

internal static class CameraRegistryTests
{
    private sealed class Unrelated : MonoBehaviour { }

    [ManagedTest("CameraRegistryTests.Run", Library = LibraryUse.Before, InFullRun = true, Order = 175)]

    public static void Run()
    {
        DisunityHost.LoadWorld();
        try
        {
            Lifecycle();
            SceneLifecycle();
            IndependentOfUnrelatedComponents();
        }
        finally { DisunityHost.UnloadWorld(); }
        Expect.Equal(0, Camera.allCamerasCount, "unloading the world clears cameras");
        Console.WriteLine("PASS: camera discovery matches the brute-force scan without traversing unrelated components");
    }

    private static void MatchesScan(string phase)
    {
        var expected = DisunityHost.ActiveObjects()
            .SelectMany(owner => DisunityHost.Components(owner).OfType<Camera>())
            .Where(camera => camera.enabled).ToArray();
        Expect.Sequence(expected, Camera.allCameras, phase);
        Expect.Equal(expected.Length, Camera.allCamerasCount, phase);
        var result = new Camera[expected.Length + 1];
        Expect.Equal(expected.Length, Camera.GetAllCameras(result), phase);
        Expect.Sequence(expected, result[..expected.Length], phase);
        Expect.That(result[^1] is null, "GetAllCameras leaves the tail untouched");
        Expect.Sequence(expected.OrderBy(camera => camera.depth), Camera.RenderOrder(), phase);
    }

    private static void Lifecycle()
    {
        var first = new GameObject();
        var second = new GameObject().AddComponent<Camera>();
        var late = first.AddComponent<Camera>();
        var sibling = first.AddComponent<Camera>();
        MatchesScan("equal depths on owners created in a different order from cameras");
        second.depth = -3;
        MatchesScan("depth changed after creation");
        second.enabled = false;
        first.SetActive(false);
        MatchesScan("disabled camera and inactive owner");
        second.enabled = true;
        second.transform.SetParent(first.transform, false);
        MatchesScan("enabled child under inactive parent");
        first.SetActive(true);
        var clone = EngineObject.Instantiate(second);
        MatchesScan("reactivated hierarchy and cloned camera");
        using (var construction = DisunityHost.BeginConstruction())
        {
            construction.CreateGameObject().AddComponent<Camera>();
            MatchesScan("unactivated construction is hidden");
        }
        MatchesScan("aborted construction is gone");
        EngineObject.Destroy(late);
        Expect.That(Camera.allCameras.Contains(late), "deferred component destruction is visible until retirement");
        MatchesScan("deferred destruction before retirement");
        EngineObject.DestroyImmediate(sibling);
        MatchesScan("immediate component destruction");
        DisunityHost.Step(0);
        MatchesScan("deferred component retirement");
        EngineObject.DestroyImmediate(first);
        MatchesScan("immediate owner destruction includes child cameras");
        EngineObject.Destroy(clone.gameObject);
        MatchesScan("deferred owner destruction");
        DisunityHost.Step(0);
        MatchesScan("deferred owner retirement");
    }

    private static void SceneLifecycle()
    {
        var camera = PlayerCameraPlanTests.CameraJson(orthographic: false);
        using var loaded = PlayerCameraPlanTests.Load(camera);
        var original = loaded.Objects[0].GetComponent<Camera>()!;
        Expect.Sequence([original], Camera.allCameras, "scene load registers a camera");
        MatchesScan("scene load");
        var replacement = PlayerCameraPlanTests.Plan(camera).Replace("level0", "level1").Replace("Rig", "Replacement");
        DisunityHost.SetBuildScenes([new("Replacement", "Assets/Replacement.unity", () => replacement)],
            new SceneLoadOptions(typeof(CameraRegistryTests).Assembly, _ => []));
        SceneManager.LoadScene("Replacement");
        DisunityHost.Step(0);
        Expect.Sequence([GameObject.Find("Replacement")!.GetComponent<Camera>()!], Camera.allCameras, "scene switch removes the previous camera");
        MatchesScan("scene unload and replacement");
    }

    private static void IndependentOfUnrelatedComponents()
    {
        RenderOrderAllocation();
        var before = RenderOrderAllocation();
        for (var i = 0; i < 128; i++) new GameObject().AddComponent<Unrelated>();
        Expect.Equal(before, RenderOrderAllocation(), "RenderOrder allocates no component walks for unrelated objects");
    }

    private static long RenderOrderAllocation()
    {
        var before = GC.GetAllocatedBytesForCurrentThread();
        for (var i = 0; i < 32; i++) Camera.RenderOrder();
        return GC.GetAllocatedBytesForCurrentThread() - before;
    }
}
