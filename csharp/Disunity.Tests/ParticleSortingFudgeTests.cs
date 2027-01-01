using Disunity.Hosting;
using UnityEngine;

internal static class ParticleSortingFudgeTests
{
    [ManagedTest("ParticleSortingFudgeTests.Run", Library = LibraryUse.Before, InFullRun = true, Order = 286)]
    public static void Run()
    {
        DisunityHost.LoadWorld();
        try
        {
            var system = new GameObject("particles").AddComponent<ParticleSystem>();
            var renderer = system.GetComponent<ParticleSystemRenderer>()!;
            Expect.Equal(0f, renderer.sortingFudge, "sortingFudge defaults to zero");
            renderer.sortingFudge = 2.5f;
            Expect.Equal(2.5f, renderer.sortingFudge, "sortingFudge reads back after set");
            var clone = UnityEngine.Object.Instantiate(system);
            Expect.Equal(2.5f, clone.GetComponent<ParticleSystemRenderer>()!.sortingFudge, "a clone keeps sortingFudge");
        }
        finally { DisunityHost.UnloadWorld(); }
    }
}
