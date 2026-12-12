using System.Text.Json;
using Disunity.Hosting;
using Disunity.Play;
using UnityEngine;
using UnityEngine.SceneManagement;
using Random = UnityEngine.Random;

/// <summary>A built player's start seeds <see cref="UnityEngine.Random"/> from the request's
/// <c>seed</c> before its scene loads, so two runs of one seed hold the same generator state when
/// the scene loads and a request without one leaves the generator alone.</summary>
internal static class PlayerSeedTests
{
    private const int Seed = 7;

    private sealed class Recorder : MonoBehaviour
    {
        public static Random.State State;
        private void Awake() => State = Random.state;
    }

    [ManagedTest("PlayerSeedTests.Run", Library = LibraryUse.Before, InFullRun = true, Order = 275)]
    public static void Run()
    {
        DisunityHost.LoadWorld();
        try
        {
            ASeedRewritesRandomBeforeTheSceneLoads();
            TwoStartsOfOneSeedHoldTheSameStateAtSceneLoad();
            ARequestWithoutASeedLeavesTheStateAlone();
        }
        finally
        {
            DisunityHost.UnloadWorld();
            SceneManager.ClearHandlers();
        }
        Console.WriteLine("PASS: a player request's seed rewrites Random before the scene loads, and no seed leaves it alone");
    }

    /// <summary>One start of a player's request: the seed step runs, then a scene whose Awake
    /// records the generator's state, the moment a game script first reads it in a run.</summary>
    private static Random.State Start(JsonElement request)
    {
        Recorder.State = default;
        Random.State? recorded = null;
        SceneManager.sceneLoaded += (_, _) => recorded = Recorder.State;
        try
        {
            PlayerRun.Seed(request);
            LoadScene();
        }
        finally { SceneManager.ClearHandlers(); }
        Expect.That(recorded is not null, "the scene loaded and its recorder ran");
        return recorded!.Value;
    }

    private static void LoadScene()
    {
        var plan = """{"scene":"level0","objects":[{"name":"Recorder","tag":"Untagged","layer":0,"active":true,"parent":null,"template":false,"position":[0,0,0],"rotation":[0,0,0,1],"scale":[1,1,1],"rect":null,"components":[{"type":"Script","class":"PlayerSeedTests/Recorder","assembly":"Disunity.Tests","enabled":true,"fields":{}}]}],"assets":[],"sprites":[],"textures":[],"fonts":[],"axes":[],"differences":[]}""";
        using var loaded = DisunityHost.LoadScene(plan,
            new SceneLoadOptions(typeof(PlayerSeedTests).Assembly, _ => [])
            {
                Assemblies = _ => typeof(PlayerSeedTests).Assembly,
            });
        Expect.That(loaded.Objects.Count == 1, "the scene loads with its recorder");
    }

    private static void ASeedRewritesRandomBeforeTheSceneLoads()
    {
        Random.InitState(Seed + 1);
        var seeded = Start(Request($$"""{"seed":{{Seed}}}"""));
        Random.InitState(Seed);
        Expect.Equal(Random.state, seeded, "the scene load sees the seeded state");
    }

    private static void TwoStartsOfOneSeedHoldTheSameStateAtSceneLoad()
    {
        var first = Start(Request($$"""{"seed":{{Seed}}}"""));
        var second = Start(Request($$"""{"seed":{{Seed}}}"""));
        Expect.Equal(first, second, "two runs of one seed hold the same state at the scene load");
    }

    private static void ARequestWithoutASeedLeavesTheStateAlone()
    {
        Random.InitState(Seed);
        var before = Random.state;
        var state = Start(Request("""{"first_texture":1}"""));
        Expect.Equal(before, state, "a request with no seed does not touch the generator");
    }

    private static JsonElement Request(string json) => JsonDocument.Parse(json).RootElement;
}
