using Disunity.Hosting;
using UnityEngine;

/// <summary>ParticleSystem simulation: birth, emission over time, bursts, ageing, movement, death and the step the
/// host runs once a frame.</summary>
internal static class ParticleSimulationTests
{
    [ManagedTest("ParticleSimulationTests.Run", Library = LibraryUse.Before, InFullRun = true, Order = 282)]
    public static void Run()
    {
        Action[] births =
        [
            OneLongStepGivesDifferentAges, ABirthTakesItsStartValues, ASizeWithoutSize3DIsUniform,
            ParticlesAgeMoveAndDie, AParticleDeadByTheEndOfItsStepIsNotAdded, TheFrameSettingsFadeInAndOut,
        ];
        Action[] emission =
        [
            TheRateCarriesItsFraction, TheLimitHolds, BurstsFireInEachCycle, BurstsRepeatAndRoll,
            StartDelayHoldsBackEmission, ASystemThatDoesNotLoopStopsEmitting, DisabledEmissionAddsNothing,
            EqualSeedsGiveEqualParticles, UnityRandomIsUntouched, RateOverDistanceIsLoggedOnce,
        ];
        Action[] frames =
        [
            AFrameStepsAPlayingSystem, AFrameAppliesSpeedAndUnscaledTime, APausedSystemHolds, AStoppedSystemsParticlesAgeOut,
            AFinishedSystemStops, PlayAfterStopStartsTheEmissionAgain, InactiveAndDestroyedSystemsAreNotStepped,
            ForceUpdateCanvasesDoesNotAdvance,
        ];
        InWorlds(births);
        Console.WriteLine("PASS: particles are born with their start values, age, move and die");
        InWorlds(emission);
        Console.WriteLine("PASS: rate, bursts, limit, delay and duration emit the expected particles from a seeded generator");
        InWorlds(frames);
        Console.WriteLine("PASS: each frame steps the active particle systems once");
    }

    private static void InWorlds(Action[] tests)
    {
        foreach (var test in tests)
        {
            DisunityHost.LoadWorld();
            try { test(); }
            finally { DisunityHost.UnloadWorld(); }
        }
    }

    /// <summary>A system with no shape, start speed 0, the given constant rate and lifetime, and seed 1.</summary>
    private static ParticleSystem NewSystem(float rate, float lifetime)
    {
        var system = new GameObject("particles").AddComponent<ParticleSystem>();
        var (main, emission, shape) = (system.main, system.emission, system.shape);
        main.startLifetime = lifetime;
        main.startSpeed = 0f;
        emission.rateOverTime = rate;
        shape.enabled = false;
        system.SetSeed(1);
        return system;
    }

    private static ParticleSystem.Particle[] Particles(ParticleSystem system)
    {
        var particles = new ParticleSystem.Particle[system.particleCount];
        system.GetParticles(particles);
        return particles;
    }

    private static ParticleSystem.Particle Moving(float remaining) => new()
    {
        startLifetime = 1f, remainingLifetime = remaining, velocity = new Vector3(1f, 0f, 0f),
    };

    private static void SetBursts(ParticleSystem system, params ParticleSystem.Burst[] bursts)
    {
        var emission = system.emission;
        emission.bursts = bursts;
    }

    private static void SetCycle(ParticleSystem system, float duration, bool loop)
    {
        var main = system.main;
        main.duration = duration;
        main.loop = loop;
    }

    private static void OneLongStepGivesDifferentAges()
    {
        var system = NewSystem(10f, 5f);
        system.Step(1f);
        var particles = Particles(system);
        Expect.Equal(10, particles.Length, "one step of 1 s at rate 10 emits ten particles");
        Expect.Equal(10, particles.Select(p => p.remainingLifetime).Distinct().Count(), "the ten particles have ten ages");
        Expect.Near(4.1f, particles.Min(p => p.remainingLifetime), "the oldest particle of the step has aged 0.9 s");
        Expect.Near(5f, particles.Max(p => p.remainingLifetime), "the last particle of the step has not aged");
        Expect.Equal(10, particles.Select(p => p.randomSeed).Distinct().Count(), "each particle gets its own random seed");
    }

    private static void ABirthTakesItsStartValues()
    {
        var system = NewSystem(1f, 4f);
        var main = system.main;
        main.startSpeed = 2f;
        main.startSize3D = true;
        main.startSize = 1f;
        main.startSizeY = 2f;
        main.startSizeZ = 3f;
        main.startRotation = Mathf.PI / 2f;
        main.startColor = Color.red;
        system.Step(1.5f);
        Expect.Equal(1, system.particleCount, "rate 1 emits one particle in 1.5 s");
        var particle = Particles(system)[0];
        Expect.Near(4f, particle.startLifetime, "start lifetime at birth");
        Expect.Near(3.5f, particle.remainingLifetime, "a particle ages for the rest of its step");
        Expect.That(particle.velocity == new Vector3(0f, 0f, 2f), $"start speed along forward, got {particle.velocity}");
        Expect.That(particle.position == new Vector3(0f, 0f, 1f), $"born at the origin and moved for 0.5 s, got {particle.position}");
        Expect.That(particle.startSize3D == new Vector3(1f, 2f, 3f), $"3D start size, got {particle.startSize3D}");
        Expect.Near(90f, particle.rotation, "start rotation in radians becomes degrees", 1e-3f);
        Expect.Equal(new Color32(255, 0, 0, 255), particle.startColor, "start colour at birth");
    }

    private static void ASizeWithoutSize3DIsUniform()
    {
        var system = NewSystem(1f, 4f);
        var main = system.main;
        main.startSize = 2f;
        main.startSizeY = 5f;
        system.Step(1f);
        Expect.Equal(1, system.particleCount, "one particle for the uniform size");
        var size = Particles(system)[0].startSize3D;
        Expect.That(size == new Vector3(2f, 2f, 2f), $"without 3D start size the x curve sets every axis, got {size}");
    }

    private static void ParticlesAgeMoveAndDie()
    {
        var system = NewSystem(0f, 1f);
        system.SetParticles([Moving(1f)]);
        system.Step(0.25f);
        Expect.Equal(1, system.particleCount, "a particle lives on after part of its lifetime");
        Expect.Near(0.75f, Particles(system)[0].remainingLifetime, "a step ages a particle");
        Expect.Near(0.25f, Particles(system)[0].position.x, "a step moves a particle by its velocity");
        system.Step(0.75f);
        Expect.Equal(0, system.particleCount, "a particle whose lifetime ends is removed");
    }

    private static void AParticleDeadByTheEndOfItsStepIsNotAdded()
    {
        var system = NewSystem(10f, 0.25f);
        system.Step(1f);
        Expect.Equal(3, system.particleCount, "only the particles younger than their lifetime are added");
    }

    /// <summary>The settings of the END YEAR button's <c>frame</c> object.</summary>
    private static ParticleSystem FrameGlow()
    {
        var system = NewSystem(1f, 1f);
        SetCycle(system, 1f, true);
        var (main, color) = (system.main, system.colorOverLifetime);
        main.maxParticles = 1;
        main.startSize = 1f;
        main.startColor = Color.white;
        var gradient = new Gradient();
        gradient.SetKeys(
            [new GradientColorKey(new Color(1f, 0.949f, 0.486f), 0f), new GradientColorKey(new Color(1f, 0.767f, 0.401f), 0.447f),
                new GradientColorKey(new Color(1f, 0.937f, 0.42f), 0.982f)],
            [new GradientAlphaKey(0f, 0f), new GradientAlphaKey(1f, 0.453f), new GradientAlphaKey(0f, 1f)]);
        color.enabled = true;
        color.color = gradient;
        return system;
    }

    private static void TheFrameSettingsFadeInAndOut()
    {
        var system = FrameGlow();
        var alphas = new List<int>();
        for (var i = 0; i < 8; i++) system.Step(0.125f);
        for (var i = 0; i < 8; i++)
        {
            Expect.Equal(1, system.particleCount, $"the frame glow holds one particle at step {i}");
            alphas.Add(Particles(system)[0].GetCurrentColor(system).a);
            system.Step(0.125f);
        }
        var peak = alphas.IndexOf(alphas.Max());
        Expect.Equal(0, alphas[0], "the frame glow starts transparent");
        Expect.That(alphas.Max() > 200 && alphas[^1] < 80, $"the frame glow peaks and fades, got {string.Join(",", alphas)}");
        Expect.That(Enumerable.Range(1, 7).All(i => i <= peak ? alphas[i] > alphas[i - 1] : alphas[i] < alphas[i - 1]),
            $"the frame glow's alpha rises and then falls, got {string.Join(",", alphas)}");
        Expect.Equal(1, system.particleCount, "the next frame glow replaces the dead one");
        Expect.Equal(0, (int)Particles(system)[0].GetCurrentColor(system).a, "the replacement starts transparent");
    }

    private static void TheRateCarriesItsFraction()
    {
        var system = NewSystem(10f, 5f);
        system.Step(0.25f);
        Expect.Equal(2, system.particleCount, "2.5 particles emit two");
        system.Step(0.25f);
        Expect.Equal(5, system.particleCount, "the carried half particle is emitted by the next step");
    }

    private static void TheLimitHolds()
    {
        var system = NewSystem(10f, 5f);
        var main = system.main;
        main.maxParticles = 5;
        system.Step(1f);
        Expect.Equal(5, system.particleCount, "the live count does not exceed maxParticles");
        main.maxParticles = 2;
        system.Step(0.5f);
        Expect.Equal(5, system.particleCount, "a lowered limit keeps the live particles and adds nothing");

        var single = NewSystem(1f, 1f);
        var singleMain = single.main;
        singleMain.maxParticles = 1;
        single.Step(1f);
        single.Step(1f);
        Expect.Equal(1, single.particleCount, "a full system emits again in the step in which its particle dies");
        Expect.Near(1f, Particles(single)[0].remainingLifetime, "the dead particle is replaced by a new one");
    }

    private static void BurstsFireInEachCycle()
    {
        var system = NewSystem(0f, 100f);
        SetCycle(system, 1f, true);
        SetBursts(system, new ParticleSystem.Burst(0.5f, 3f, 1, 0f, 1f));
        system.Step(0.25f);
        Expect.Equal(0, system.particleCount, "a burst waits for its time");
        system.Step(0.5f);
        Expect.Equal(3, system.particleCount, "a burst fires when a step crosses its time");
        system.Step(1f);
        Expect.Equal(6, system.particleCount, "a burst fires again in the next cycle");
        system.Step(3f);
        Expect.Equal(15, system.particleCount, "a long step fires a burst once for each crossing");
        Expect.Near(0.75f, system.time, "the steps wrap the time of a looping system");
    }

    private static void BurstsRepeatAndRoll()
    {
        var repeated = NewSystem(0f, 100f);
        SetBursts(repeated, new ParticleSystem.Burst(0.1f, 2f, 3, 0.25f, 1f));
        repeated.Step(1f);
        Expect.Equal(6, repeated.particleCount, "a burst repeats for its cycle count");
        Expect.Near(99.1f, Particles(repeated).Min(p => p.remainingLifetime), "a burst's particles are born at the burst time");

        var endless = NewSystem(0f, 100f);
        SetCycle(endless, 2f, true);
        SetBursts(endless, new ParticleSystem.Burst(0f, 1f, 0, 0.5f, 1f));
        endless.Step(2f);
        Expect.Equal(4, endless.particleCount, "a cycle count of 0 repeats to the end of the cycle");

        var never = NewSystem(0f, 100f);
        SetBursts(never, new ParticleSystem.Burst(0f, 5f, 1, 0f, 0f));
        never.Step(1f);
        Expect.Equal(0, never.particleCount, "a burst with probability 0 does not fire");
    }

    private static void StartDelayHoldsBackEmission()
    {
        var system = NewSystem(4f, 10f);
        var main = system.main;
        main.startDelay = 1f;
        system.Step(0.75f);
        Expect.Equal(0, system.particleCount, "nothing is emitted during the start delay");
        system.Step(0.5f);
        Expect.Equal(1, system.particleCount, "emission starts when the delay ends");
        Expect.Near(0.25f, system.time, "time starts when the delay ends");
    }

    private static void ASystemThatDoesNotLoopStopsEmitting()
    {
        var system = NewSystem(4f, 10f);
        SetCycle(system, 1f, false);
        system.Play();
        system.Step(3f);
        Expect.Equal(4, system.particleCount, "a system that does not loop emits for its duration only");
        Expect.Near(1f, system.time, "the time of a system that does not loop stays at its duration");
        Expect.Near(8f, Particles(system).Max(p => p.remainingLifetime), "the last particle ages for the rest of a long step");
        Expect.That(!system.isEmitting && system.isPlaying, "isEmitting is false once emission ended");
        system.Step(1f);
        Expect.Equal(4, system.particleCount, "an ended system emits no more");
    }

    private static void DisabledEmissionAddsNothing()
    {
        var system = NewSystem(10f, 5f);
        var emission = system.emission;
        emission.enabled = false;
        SetBursts(system, new ParticleSystem.Burst(0f, 5f, 1, 0f, 1f));
        system.Step(1f);
        Expect.Equal(0, system.particleCount, "disabled emission adds no particles");
        Expect.Near(1f, system.time, "disabled emission still advances time");
    }

    private static ParticleSystem Varied(uint seed)
    {
        var system = NewSystem(10f, 5f);
        var main = system.main;
        main.startLifetime = new ParticleSystem.MinMaxCurve(2f, 8f);
        main.startSpeed = new ParticleSystem.MinMaxCurve(1f, 9f);
        main.startSize = new ParticleSystem.MinMaxCurve(1f, 3f);
        main.startRotation = new ParticleSystem.MinMaxCurve(0f, 3f);
        main.startColor = new ParticleSystem.MinMaxGradient(Color.black, Color.white);
        system.SetSeed(seed);
        return system;
    }

    private static string[] Stepped(ParticleSystem system)
    {
        system.Step(0.5f);
        system.Step(0.75f);
        return Particles(system).Select(p =>
            $"{p.randomSeed} {p.startLifetime} {p.remainingLifetime} {p.position.z} {p.velocity.z} {p.startSize} {p.rotation} {p.startColor.r}")
            .ToArray();
    }

    private static void EqualSeedsGiveEqualParticles()
    {
        var (first, second, third) = (Stepped(Varied(7)), Stepped(Varied(7)), Stepped(Varied(8)));
        Expect.Equal(12, first.Length, "the seeded system emits");
        Expect.Sequence(first, second, "equal seeds and steps give identical particles");
        Expect.That(!first.SequenceEqual(third), "another seed gives other particles");
    }

    private static void UnityRandomIsUntouched()
    {
        UnityEngine.Random.InitState(42);
        float[] expected = [UnityEngine.Random.value, UnityEngine.Random.value];
        var system = Varied(3);
        SetBursts(system, new ParticleSystem.Burst(0f, new ParticleSystem.MinMaxCurve(1f, 4f), 1, 0f, 0.5f));
        UnityEngine.Random.InitState(42);
        system.Play();
        system.Step(1f);
        DisunityHost.Step(0.25f);
        Expect.That(system.particleCount > 0, "the playing system emitted while the sequence was watched");
        float[] actual = [UnityEngine.Random.value, UnityEngine.Random.value];
        Expect.Sequence(expected, actual, "a playing system leaves the UnityEngine.Random sequence");
    }

    private static void RateOverDistanceIsLoggedOnce()
    {
        var system = NewSystem(10f, 5f);
        var emission = system.emission;
        emission.rateOverDistance = 2f;
        var warnings = AnimationTests.Warnings(() =>
        {
            system.Step(0.5f);
            system.Step(0.5f);
        });
        Expect.Equal(1, warnings.Count(w => w.Contains("rate over distance")), "a rate over distance is logged once");

        var plain = NewSystem(10f, 5f);
        var off = NewSystem(10f, 5f);
        var offEmission = off.emission;
        offEmission.enabled = false;
        offEmission.rateOverDistance = 2f;
        var quiet = AnimationTests.Warnings(() =>
        {
            plain.Step(0.5f);
            off.Step(0.5f);
        });
        Expect.Equal(0, quiet.Count(w => w.Contains("rate over distance")), "a rate of 0 and disabled emission log nothing");
    }

    private static void AFrameStepsAPlayingSystem()
    {
        var system = NewSystem(8f, 10f);
        system.Play();
        DisunityHost.Step(0.25f);
        Expect.Equal(2, system.particleCount, "a frame emits for a playing system");
        Expect.Near(0.25f, system.time, "a frame advances a playing system once");
    }

    private static void AFrameAppliesSpeedAndUnscaledTime()
    {
        var fast = NewSystem(0f, 1f);
        var fastMain = fast.main;
        fastMain.simulationSpeed = 2f;
        var scaled = NewSystem(0f, 1f);
        var unscaled = NewSystem(0f, 1f);
        var unscaledMain = unscaled.main;
        unscaledMain.useUnscaledTime = true;
        fast.Play();
        scaled.Play();
        unscaled.Play();
        Time.timeScale = 0.5f;
        try { DisunityHost.Step(0.25f); }
        finally { Time.timeScale = 1f; }
        Expect.Near(0.25f, fast.time, "simulation speed scales the frame's delta");
        Expect.Near(0.125f, scaled.time, "a system follows the scaled delta");
        Expect.Near(0.25f, unscaled.time, "useUnscaledTime follows the unscaled delta");
    }

    private static void APausedSystemHolds()
    {
        var system = NewSystem(8f, 10f);
        system.Play();
        DisunityHost.Step(0.25f);
        Expect.Equal(2, system.particleCount, "the system emits before it pauses");
        var before = Particles(system).Select(p => p.remainingLifetime).ToArray();
        system.Pause();
        DisunityHost.Step(0.25f);
        Expect.Sequence(before, Particles(system).Select(p => p.remainingLifetime), "a paused system's particles do not age or emit");
        Expect.Near(0.25f, system.time, "a paused system keeps its time");
    }

    private static void AStoppedSystemsParticlesAgeOut()
    {
        var system = NewSystem(8f, 10f);
        system.SetParticles([Moving(0.5f)]);
        DisunityHost.Step(0.25f);
        Expect.Equal(1, system.particleCount, "a stopped system emits nothing");
        Expect.Near(0.25f, Particles(system)[0].remainingLifetime, "a stopped system's particles age");
        Expect.Near(0f, system.time, "a stopped system's time does not advance");
        DisunityHost.Step(0.25f);
        Expect.Equal(0, system.particleCount, "a stopped system's particles die");
    }

    private static void AFinishedSystemStops()
    {
        var system = NewSystem(4f, 0.5f);
        SetCycle(system, 0.5f, false);
        system.Play();
        DisunityHost.Step(0.25f);
        Expect.That(system.isPlaying && system.isEmitting, "the system emits within its duration");
        DisunityHost.Step(0.25f);
        Expect.That(system.isPlaying && !system.isEmitting && system.particleCount > 0, "past its duration it waits for its particles");
        DisunityHost.Step(0.25f);
        DisunityHost.Step(0.25f);
        Expect.Equal(0, system.particleCount, "the last particle dies");
        Expect.That(system.isStopped && !system.IsAlive(), "a finished system becomes Stopped");
    }

    private static void PlayAfterStopStartsTheEmissionAgain()
    {
        var system = NewSystem(2f, 10f);
        system.Play();
        system.Step(0.75f);
        system.Stop();
        system.Play();
        Expect.Equal(1, system.particleCount, "Play after Stop keeps the live particles");
        Expect.Near(0f, system.time, "Play after Stop starts at time 0");
        system.Step(0.25f);
        Expect.Equal(1, system.particleCount, "Play after Stop drops the carried fraction");
        system.Pause();
        system.Play();
        system.Step(0.25f);
        Expect.Equal(2, system.particleCount, "Play after Pause keeps the carried fraction");
    }

    private static void InactiveAndDestroyedSystemsAreNotStepped()
    {
        var inactive = NewSystem(0f, 1f);
        inactive.SetParticles([Moving(1f)]);
        inactive.gameObject.SetActive(false);
        var active = NewSystem(0f, 1f);
        active.SetParticles([Moving(1f)]);
        var destroyed = NewSystem(8f, 10f);
        destroyed.Play();
        UnityEngine.Object.DestroyImmediate(destroyed.gameObject);
        DisunityHost.Step(0.25f);
        Expect.Near(0.75f, Particles(active)[0].remainingLifetime, "an active system is stepped");
        Expect.Near(1f, Particles(inactive)[0].remainingLifetime, "an inactive system is not stepped");
        Expect.Equal(2, DisunityHost.NativeComponentsOf<ParticleSystem>().Count(), "a destroyed system leaves the live systems");
    }

    private static void ForceUpdateCanvasesDoesNotAdvance()
    {
        var system = NewSystem(8f, 10f);
        system.Play();
        DisunityHost.Step(0.25f);
        Expect.Equal(2, system.particleCount, "the frame emits before the canvases are forced");
        Canvas.ForceUpdateCanvases();
        Expect.Equal(2, system.particleCount, "ForceUpdateCanvases does not emit");
        Expect.Near(0.25f, system.time, "ForceUpdateCanvases does not advance a system");
    }
}
