using UnityEngine;

/// <summary>The noise module: a velocity read from a field of position and running time.</summary>
internal static partial class ParticleSimulationTests
{
    private static void RunNoiseTests()
    {
        Action[] noises =
        [
            NoiseOfStrengthZeroMovesNothing, NoiseStrengthBoundsTheAddedSpeed, NoiseAxesDiffer, SeparateAxesHaveTheirOwnStrength,
            DampingDividesTheStrengthByTheFrequency, TwoOctavesDifferFromOne, AFrequencyOfZeroStaysFinite,
            NoiseIsNotScaledOrTurnedInTheWorld, NoiseIsStoredUnscaledAndUnturnedInLocalSpace,
            TheNoiseScrollsWithoutWrappingWithTheLoop, EqualSeedsAndStepsGiveEqualNoise,
        ];
        InWorlds(noises);
        Console.WriteLine("PASS: noise adds a bounded, repeatable velocity to particles");
    }

    /// <summary>A system with undamped noise of the given strength.</summary>
    private static ParticleSystem Noisy(float strength)
    {
        var system = NewSystem(0f, 100f);
        var noise = system.noise;
        (noise.enabled, noise.strength, noise.damping) = (true, strength, 0f);
        return system;
    }

    /// <summary>The velocity that one step adds to still particles spread through the noise.</summary>
    private static Vector3[] Added(ParticleSystem system, float seconds = 0.1f)
    {
        system.SetParticles([.. Enumerable.Range(0, 40).Select(i => new ParticleSystem.Particle
        {
            startLifetime = 100f, remainingLifetime = 100f, position = new Vector3(0.37f, 0.53f, 0.71f) * i, randomSeed = (uint)i,
        })]);
        system.Step(seconds);
        return [.. Particles(system).Select(p => p.totalVelocity)];
    }

    private static void NoiseOfStrengthZeroMovesNothing()
    {
        Expect.That(Added(Noisy(0f)).All(v => v == Vector3.zero), "noise of strength 0 moves nothing");
    }

    private static void NoiseStrengthBoundsTheAddedSpeed()
    {
        var system = Noisy(2f);
        var added = Added(system);
        Expect.That(added.All(v => IsFinite(v) && Largest(v) <= 2f), "noise on each axis is within its strength");
        Expect.That(added.Any(v => Largest(v) > 0.2f), "noise of strength 2 moves particles");
        Expect.That(Particles(system).All(p => p.velocity == Vector3.zero), "noise is not stored in the velocity");
    }

    private static float Largest(Vector3 value) => MathF.Max(MathF.Abs(value.x), MathF.Max(MathF.Abs(value.y), MathF.Abs(value.z)));

    private static void NoiseAxesDiffer()
    {
        var added = Added(Noisy(1f));
        Expect.That(added.Any(v => MathF.Abs(v.x - v.y) > 0.01f), "noise x and y differ");
        Expect.That(added.Any(v => MathF.Abs(v.y - v.z) > 0.01f), "noise y and z differ");
    }

    private static void SeparateAxesHaveTheirOwnStrength()
    {
        var system = Noisy(1f);
        var noise = system.noise;
        (noise.separateAxes, noise.strengthY, noise.strengthZ) = (true, 0f, 0f);
        var added = Added(system);
        Expect.That(added.All(v => v.y == 0f && v.z == 0f), "separate axes of strength 0 stay still");
        Expect.That(added.Any(v => v.x != 0f), "the x axis keeps its strength");
    }

    private static void DampingDividesTheStrengthByTheFrequency()
    {
        var system = Noisy(1f);
        var noise = system.noise;
        noise.frequency = 2f;
        var undamped = Added(system);
        var damped = Noisy(1f);
        var other = damped.noise;
        (other.frequency, other.damping) = (2f, 1f);
        var halves = Added(damped);
        for (var i = 0; i < undamped.Length; i++)
        {
            Expect.That(Close(halves[i], undamped[i] * 0.5f), $"damping halves the noise at frequency 2, got {halves[i]} for {undamped[i]}");
        }
    }

    private static void TwoOctavesDifferFromOne()
    {
        var one = Added(Noisy(1f));
        var system = Noisy(1f);
        var noise = system.noise;
        noise.octaveCount = 2;
        var two = Added(system);
        Expect.That(!one.SequenceEqual(two), "a second octave changes the noise");
        Expect.That(two.All(v => IsFinite(v) && Largest(v) <= 1f), "two octaves stay within the strength");
    }

    private static void AFrequencyOfZeroStaysFinite()
    {
        var system = Noisy(1f);
        var noise = system.noise;
        (noise.frequency, noise.damping, noise.octaveCount) = (0f, 1f, 2);
        Expect.That(Added(system).All(v => IsFinite(v) && Largest(v) <= 1f), "a frequency of 0 gives finite, undamped noise");
    }

    private static void NoiseIsNotScaledOrTurnedInTheWorld()
    {
        var plain = Noisy(1f);
        var main = plain.main;
        main.simulationSpace = ParticleSystemSimulationSpace.World;
        var moved = Noisy(1f);
        var other = moved.main;
        other.simulationSpace = ParticleSystemSimulationSpace.World;
        moved.transform.localScale = new Vector3(3f, 2f, 1f);
        moved.transform.rotation = Quaternion.Euler(0f, 0f, 90f);
        Expect.That(Added(plain).SequenceEqual(Added(moved)), "noise in the world ignores the object's scale and rotation");
    }

    private static void NoiseIsStoredUnscaledAndUnturnedInLocalSpace()
    {
        var moved = Noisy(1f);
        moved.transform.localScale = new Vector3(3f, 2f, 1f);
        moved.transform.rotation = Quaternion.Euler(0f, 0f, 90f);
        Expect.That(moved.main.simulationSpace == ParticleSystemSimulationSpace.Local, "a new system is in local space");
        Expect.That(Added(Noisy(1f)).SequenceEqual(Added(moved)), "noise in local space is stored unscaled and unturned");
    }

    private static void TheNoiseScrollsWithoutWrappingWithTheLoop()
    {
        var system = Noisy(1f);
        SetCycle(system, 1f, true);
        var noise = system.noise;
        var still = Added(system, 1f);
        Expect.That(still.SequenceEqual(Added(system, 1f)), "noise that does not scroll is the same at every time");
        noise.scrollSpeed = 0.5f;
        var first = Added(system, 1f);
        Expect.That(!first.SequenceEqual(Added(system, 1f)), "scrolling noise does not repeat with the loop");
    }

    private static void EqualSeedsAndStepsGiveEqualNoise()
    {
        var system = Noisy(1f);
        var (emission, noise) = (system.emission, system.noise);
        emission.rateOverTime = 10f;
        noise.scrollSpeed = 0.5f;
        system.Simulate(1f);
        var first = Particles(system).Select(p => p.position).ToArray();
        system.Simulate(1f);
        Expect.That(first.Length > 0, "the noisy system emits");
        Expect.That(first.SequenceEqual(Particles(system).Select(p => p.position)), "equal seeds and steps give equal noise");
    }
}
