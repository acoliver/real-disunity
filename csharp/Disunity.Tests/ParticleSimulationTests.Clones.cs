using UnityEngine;

/// <summary>What a clone of a particle system starts with.</summary>
internal static partial class ParticleSimulationTests
{
    private static ParticleSystem Clone(ParticleSystem system) =>
        UnityEngine.Object.Instantiate(system.gameObject).GetComponent<ParticleSystem>()!;

    private static void ACloneStartsWithoutRuntimeState()
    {
        var source = NewSystem(2f, 10f);
        var main = source.main;
        main.startDelay = 0.5f;
        source.Play();
        source.Step(1.25f);
        var copy = Clone(source);
        Expect.Equal(0, copy.particleCount, "a clone has no particles");
        Expect.Near(0f, copy.time, "a clone starts at time 0");
        copy.Step(0.5f);
        Expect.Equal(0, copy.particleCount, "a clone waits its own start delay");
        copy.Step(0.25f);
        Expect.Equal(0, copy.particleCount, "a clone carries no emission fraction");
        Expect.Equal(1, source.particleCount, "a clone leaves its source's particles");
    }

    private static void AClonesSeedIsItsOwn()
    {
        var source = Varied(1_000_000);
        var copy = Clone(source);
        source.Simulate(1f, false, true);
        copy.Simulate(1f, false, true);
        Expect.That(copy.particleCount > 0, "the clone emits with its settings");
        Expect.That(!Snapshot(source).SequenceEqual(Snapshot(copy)), "a clone has a seed of its own");
    }

    private static void ACloneIsPrewarmed()
    {
        var source = Prewarmed(10.5f, 100f);
        var copy = Clone(source);
        Expect.That(copy.isPlaying, "a clone with play on awake plays");
        Expect.Equal(10, copy.particleCount, "a clone of a looping system with prewarm is prewarmed");
        Expect.Equal(0, source.particleCount, "cloning leaves the source unstarted");
    }
}
