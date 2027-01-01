using UnityEngine;

/// <summary>Gravity, force, velocity and rotation over lifetime, the spaces and scales they act in, and the modules
/// that are logged as not simulated.</summary>
internal static partial class ParticleSimulationTests
{
    private static void RunMotionTests()
    {
        Action[] forces =
        [
            GravityPullsAParticleDown, GravityTurnsIntoALocalSystem, GravityIsNeitherTurnedNorScaledInTheWorld,
            AForceAcceleratesALocalParticle, AForceTurnsWithTheObjectInTheWorld, AWorldForceAndVelocityTakeTheParticleScale,
            LocalSpaceStoresMotionUnscaled, CurvesAreReadAtTheAgeAtTheStartOfTheStep, ABirthInsideAStepMovesForItsRest,
        ];
        Action[] velocities =
        [
            VelocityOverLifetimeIsNotAccumulated, AVelocityTurnsBetweenItsSpaceAndTheSystems, TheSpeedModifierScalesTheMovement,
            EachUseHasItsOwnLastingFactor, RotationOverLifetimeTurnsAParticle, DisabledModulesMoveNothing,
        ];
        Action[] rest =
        [
            UnsimulatedModulesAreEachLoggedOnce, ModulesThatAreOffOrSimulatedLogNothing,
            ALogHandlerMayClearDuringAPrewarm, TheEndTurnSettingsStayInTheirBounds,
        ];
        InWorlds(forces);
        Console.WriteLine("PASS: gravity and force accelerate particles in the system's simulation space");
        InWorlds(velocities);
        Console.WriteLine("PASS: velocity and rotation over lifetime move and turn particles");
        Action[] edges =
        [
            AnInfiniteLifetimeReadsCurvesAtAgeZero, GravityKeepsItsWorldSpeedInAScaledLocalSystem,
            AWorldVelocityKeepsItsWorldSpeedInAScaledLocalSystem, ShapeScalingOnlyTurnsWorldDirections,
            AZeroScaleAxisStoresNoWorldMotion,
        ];
        InWorlds(edges);
        Console.WriteLine("PASS: infinite lifetimes stay finite and world directions keep their speed in a scaled local system");
        InWorlds(rest);
        Console.WriteLine("PASS: unsimulated modules are logged once and the END YEAR system stays in bounds");
    }

    /// <summary>A system without a shape or start speed in the given space, on an object turned a quarter about z, so
    /// that its x axis points up and its y axis to world -x.</summary>
    private static ParticleSystem Turned(ParticleSystemSimulationSpace space)
    {
        var system = InSpace(space);
        var main = system.main;
        main.startSpeed = 0f;
        system.transform.rotation = Quaternion.Euler(0f, 0f, 90f);
        return system;
    }

    private static void SetForce(ParticleSystem system, float x)
    {
        var force = system.forceOverLifetime;
        force.enabled = true;
        force.x = x;
    }

    private static void SetVelocity(ParticleSystem system, float x)
    {
        var velocity = system.velocityOverLifetime;
        velocity.enabled = true;
        velocity.x = x;
    }

    private static void SetGravity(ParticleSystem system)
    {
        var main = system.main;
        main.gravityModifier = 1f;
    }

    private static ParticleSystem.Particle StepOne(ParticleSystem system, float seconds)
    {
        system.Emit(1);
        system.Step(seconds);
        return Particles(system)[0];
    }

    private static void ExpectMotion(ParticleSystem.Particle particle, Vector3 position, Vector3 velocity, string what)
    {
        Expect.That(Close(particle.position, position), $"{what}: position, expected {position}, got {particle.position}");
        Expect.That(Close(particle.velocity, velocity), $"{what}: velocity, expected {velocity}, got {particle.velocity}");
    }

    private static void GravityPullsAParticleDown()
    {
        var system = InSpace(ParticleSystemSimulationSpace.Local);
        var main = system.main;
        main.startSpeed = 0f;
        SetGravity(system);
        var gravity = Physics.gravity;
        ExpectMotion(StepOne(system, 0.5f), gravity * 0.25f, gravity * 0.5f, "gravity in the first step");
        system.Step(0.5f);
        ExpectMotion(Particles(system)[0], gravity * 0.75f, gravity, "gravity adds up in the stored velocity");
    }

    private static void GravityTurnsIntoALocalSystem()
    {
        var system = Turned(ParticleSystemSimulationSpace.Local);
        SetGravity(system);
        var fall = Physics.gravity.y;
        ExpectMotion(StepOne(system, 0.5f), new Vector3(fall * 0.25f, 0f, 0f), new Vector3(fall * 0.5f, 0f, 0f),
            "gravity in a turned local system");
    }

    private static void GravityIsNeitherTurnedNorScaledInTheWorld()
    {
        var system = Turned(ParticleSystemSimulationSpace.World);
        system.transform.localScale = new Vector3(3f, 2f, 1f);
        SetGravity(system);
        var gravity = Physics.gravity;
        ExpectMotion(StepOne(system, 0.5f), gravity * 0.25f, gravity * 0.5f, "gravity in a turned and scaled world system");
    }

    private static void AForceAcceleratesALocalParticle()
    {
        var system = Turned(ParticleSystemSimulationSpace.Local);
        SetForce(system, 2f);
        ExpectMotion(StepOne(system, 0.5f), new Vector3(0.5f, 0f, 0f), new Vector3(1f, 0f, 0f), "a force in local space");
    }

    private static void AForceTurnsWithTheObjectInTheWorld()
    {
        var system = Turned(ParticleSystemSimulationSpace.World);
        SetForce(system, 2f);
        ExpectMotion(StepOne(system, 0.5f), new Vector3(0f, 0.5f, 0f), new Vector3(0f, 1f, 0f), "a force in world space");
    }

    private static void AWorldForceAndVelocityTakeTheParticleScale()
    {
        var expected = new (ParticleSystemScalingMode Mode, float Scale)[]
        {
            (ParticleSystemScalingMode.Local, 3f), (ParticleSystemScalingMode.Shape, 1f),
        };
        foreach (var (mode, scale) in expected)
        {
            var system = Turned(ParticleSystemSimulationSpace.World);
            var main = system.main;
            main.scalingMode = mode;
            system.transform.localScale = new Vector3(3f, 1f, 1f);
            SetForce(system, 2f);
            SetVelocity(system, 4f);
            var particle = StepOne(system, 0.5f);
            ExpectMotion(particle, new Vector3(0f, 2.5f * scale, 0f), new Vector3(0f, scale, 0f),
                $"force and velocity in the world, {mode} scaling");
            Expect.That(Close(particle.totalVelocity, new Vector3(0f, 5f * scale, 0f)), $"{mode} scaling: total velocity, got {particle.totalVelocity}");
        }
    }

    private static void LocalSpaceStoresMotionUnscaled()
    {
        var system = Turned(ParticleSystemSimulationSpace.Local);
        var main = system.main;
        main.scalingMode = ParticleSystemScalingMode.Hierarchy;
        system.transform.localScale = new Vector3(3f, 2f, 5f);
        SetForce(system, 2f);
        SetVelocity(system, 4f);
        ExpectMotion(StepOne(system, 0.5f), new Vector3(2.5f, 0f, 0f), new Vector3(1f, 0f, 0f), "local motion is stored unscaled");
    }

    private static void AnInfiniteLifetimeReadsCurvesAtAgeZero()
    {
        var system = NewSystem(0f, float.PositiveInfinity);
        var (force, size) = (system.forceOverLifetime, system.sizeOverLifetime);
        (force.enabled, force.x) = (true, new ParticleSystem.MinMaxCurve(1f, AnimationCurve.Linear(0f, 2f, 1f, 10f)));
        (size.enabled, size.size) = (true, new ParticleSystem.MinMaxCurve(1f, AnimationCurve.Linear(0f, 3f, 1f, 7f)));
        StepOne(system, 0.5f);
        system.Step(0.5f);
        Expect.Equal(1, system.particleCount, "a particle with an infinite lifetime stays alive");
        var particle = Particles(system)[0];
        var current = particle.GetCurrentSize3D(system);
        Expect.That(IsFinite(particle.position), $"the position of an endless particle is finite, got {particle.position}");
        Expect.That(IsFinite(particle.velocity), $"the velocity of an endless particle is finite, got {particle.velocity}");
        Expect.That(IsFinite(current), $"the current size of an endless particle is finite, got {current}");
        Expect.That(Close(particle.velocity, new Vector3(2f, 0f, 0f)), $"the force curve is read at age 0, got {particle.velocity}");
        Expect.That(Close(current, new Vector3(3f, 3f, 3f)), $"the size curve is read at age 0, got {current}");
    }

    /// <summary>A local system on an object turned about all three axes, so that with an uneven scale, turning
    /// before dividing by it differs from dividing first.</summary>
    private static ParticleSystem Skewed(ParticleSystemScalingMode mode, Vector3 scale)
    {
        var system = InSpace(ParticleSystemSimulationSpace.Local);
        var main = system.main;
        main.startSpeed = 0f;
        main.scalingMode = mode;
        system.transform.rotation = Quaternion.Euler(30f, 40f, 50f);
        system.transform.localScale = scale;
        return system;
    }

    /// <summary>The world vector that drawing makes of a local system's stored one.</summary>
    private static Vector3 Drawn(ParticleSystem system, Vector3 stored) =>
        system.transform.rotation * Vector3.Scale(stored, system.ParticleScale);

    private static void SetWorldVelocity(ParticleSystem system, Vector3 speed)
    {
        var velocity = system.velocityOverLifetime;
        velocity.enabled = true;
        velocity.space = ParticleSystemSimulationSpace.World;
        (velocity.x, velocity.y, velocity.z) = (speed.x, speed.y, speed.z);
    }

    private static void GravityKeepsItsWorldSpeedInAScaledLocalSystem()
    {
        var system = Skewed(ParticleSystemScalingMode.Hierarchy, new Vector3(3f, 2f, 5f));
        SetGravity(system);
        var particle = StepOne(system, 0.5f);
        var (velocity, position) = (Drawn(system, particle.velocity), Drawn(system, particle.position));
        Expect.That(Close(velocity, Physics.gravity * 0.5f), $"gravity velocity as drawn from a scaled local system, got {velocity}");
        Expect.That(Close(position, Physics.gravity * 0.25f), $"gravity position as drawn from a scaled local system, got {position}");
    }

    private static void AWorldVelocityKeepsItsWorldSpeedInAScaledLocalSystem()
    {
        var system = Skewed(ParticleSystemScalingMode.Hierarchy, new Vector3(3f, 2f, 5f));
        var speed = new Vector3(1f, 2f, 3f);
        SetWorldVelocity(system, speed);
        var particle = StepOne(system, 0.5f);
        var (velocity, position) = (Drawn(system, particle.totalVelocity), Drawn(system, particle.position));
        Expect.That(Close(velocity, speed), $"a world velocity as drawn from a scaled local system, got {velocity}");
        Expect.That(Close(position, speed * 0.5f), $"a world velocity's movement as drawn from a scaled local system, got {position}");
    }

    private static void ShapeScalingOnlyTurnsWorldDirections()
    {
        var system = Skewed(ParticleSystemScalingMode.Shape, new Vector3(3f, 2f, 5f));
        var speed = new Vector3(1f, 2f, 3f);
        SetGravity(system);
        SetWorldVelocity(system, speed);
        var particle = StepOne(system, 0.5f);
        var turn = system.transform.rotation;
        var (fallen, added) = (turn * particle.velocity, turn * (particle.totalVelocity - particle.velocity));
        Expect.That(system.ParticleScale == Vector3.one, $"shape scaling has a particle scale of 1, got {system.ParticleScale}");
        Expect.That(Close(fallen, Physics.gravity * 0.5f), $"shape scaling only turns gravity, got {fallen}");
        Expect.That(Close(added, speed), $"shape scaling only turns a world velocity, got {added}");
    }

    private static void AZeroScaleAxisStoresNoWorldMotion()
    {
        var system = Skewed(ParticleSystemScalingMode.Hierarchy, new Vector3(3f, 0f, 5f));
        var speed = new Vector3(1f, 2f, 3f);
        SetGravity(system);
        SetWorldVelocity(system, speed);
        var particle = StepOne(system, 0.5f);
        var inverse = Quaternion.Inverse(system.transform.rotation);
        var (fall, added) = (inverse * (Physics.gravity * 0.5f), inverse * speed);
        var velocity = new Vector3(fall.x / 3f, 0f, fall.z / 5f);
        var total = velocity + new Vector3(added.x / 3f, 0f, added.z / 5f);
        var (position, stored, moving) = (particle.position, particle.velocity, particle.totalVelocity);
        Expect.That(IsFinite(position), $"a scale of 0 keeps the position finite, got {position}");
        Expect.That(IsFinite(stored), $"a scale of 0 keeps the velocity finite, got {stored}");
        Expect.That(IsFinite(moving), $"a scale of 0 keeps the total velocity finite, got {moving}");
        Expect.That(position.y == 0f, $"no position is stored along a scale of 0, got {position}");
        Expect.That(stored.y == 0f, $"no velocity is stored along a scale of 0, got {stored}");
        Expect.That(moving.y == 0f, $"no total velocity is stored along a scale of 0, got {moving}");
        Expect.That(Close(stored, velocity), $"gravity on the other axes beside a scale of 0, expected {velocity}, got {stored}");
        Expect.That(Close(moving, total), $"total velocity on the other axes beside a scale of 0, expected {total}, got {moving}");
    }

    private static void CurvesAreReadAtTheAgeAtTheStartOfTheStep()
    {
        var system = NewSystem(0f, 10f);
        var force = system.forceOverLifetime;
        force.enabled = true;
        force.x = new ParticleSystem.MinMaxCurve(1f, AnimationCurve.Linear(0f, 0f, 1f, 10f));
        Expect.Near(0f, StepOne(system, 5f).velocity.x, "the force at age 0 acts in the first step");
        system.Step(2f);
        Expect.Near(10f, Particles(system)[0].velocity.x, "the force at age 0.5 acts in the second step", 1e-3f);
    }

    private static void ABirthInsideAStepMovesForItsRest()
    {
        var system = NewSystem(1f, 10f);
        SetForce(system, 2f);
        system.Step(1.5f);
        Expect.Equal(1, system.particleCount, "rate 1 emits one particle in 1.5 s");
        ExpectMotion(Particles(system)[0], new Vector3(0.5f, 0f, 0f), new Vector3(1f, 0f, 0f), "a force on a birth inside a step");
    }

    private static void VelocityOverLifetimeIsNotAccumulated()
    {
        var system = NewSystem(0f, 10f);
        SetVelocity(system, 2f);
        StepOne(system, 0.5f);
        system.Step(0.5f);
        var particle = Particles(system)[0];
        ExpectMotion(particle, new Vector3(2f, 0f, 0f), Vector3.zero, "velocity over lifetime");
        Expect.That(Close(particle.totalVelocity, new Vector3(2f, 0f, 0f)), $"total velocity holds the added part, got {particle.totalVelocity}");
    }

    private static void AVelocityTurnsBetweenItsSpaceAndTheSystems()
    {
        const ParticleSystemSimulationSpace local = ParticleSystemSimulationSpace.Local;
        const ParticleSystemSimulationSpace world = ParticleSystemSimulationSpace.World;
        const ParticleSystemSimulationSpace custom = ParticleSystemSimulationSpace.Custom;
        var cases = new (ParticleSystemSimulationSpace Module, ParticleSystemSimulationSpace System, Vector3 Moved, string What)[]
        {
            (local, world, new Vector3(0f, 1f, 0f), "a local velocity is turned into the world"),
            (world, local, new Vector3(0f, -1f, 0f), "a world velocity is turned into the object"),
            (world, world, new Vector3(1f, 0f, 0f), "a world velocity in world space is not turned"),
            (local, local, new Vector3(1f, 0f, 0f), "a local velocity in local space is not turned"),
            (custom, local, new Vector3(0f, -1f, 0f), "a custom velocity space counts as world"),
        };
        foreach (var (module, space, moved, what) in cases)
        {
            var system = Turned(space);
            var velocity = system.velocityOverLifetime;
            SetVelocity(system, 2f);
            velocity.space = module;
            ExpectMotion(StepOne(system, 0.5f), moved, Vector3.zero, what);
        }
    }

    private static void TheSpeedModifierScalesTheMovement()
    {
        var system = NewSystem(0f, 10f);
        var (main, velocity) = (system.main, system.velocityOverLifetime);
        main.startSpeed = 1f;
        SetVelocity(system, 1f);
        velocity.speedModifier = 2f;
        ExpectMotion(StepOne(system, 0.5f), new Vector3(1f, 0f, 1f), new Vector3(0f, 0f, 1f), "the speed modifier");
    }

    private static void EachUseHasItsOwnLastingFactor()
    {
        var system = NewSystem(0f, 10f);
        var (velocity, force) = (system.velocityOverLifetime, system.forceOverLifetime);
        var spread = new ParticleSystem.MinMaxCurve(-1f, 1f);
        (velocity.enabled, velocity.x, velocity.y) = (true, spread, spread);
        system.Emit(20);
        system.Step(0.5f);
        var first = Particles(system).Select(p => p.totalVelocity).ToArray();
        Expect.That(first.Any(v => MathF.Abs(v.x - v.y) > 0.01f), "velocity x and y have factors of their own");
        system.Step(0.5f);
        Expect.That(first.SequenceEqual(Particles(system).Select(p => p.totalVelocity)), "a particle keeps its factors for life");
        (velocity.enabled, force.enabled, force.x, force.y) = (false, true, spread, spread);
        system.Step(0.5f);
        Expect.That(Particles(system).Any(p => MathF.Abs(p.velocity.x - p.velocity.y) > 0.01f), "force x and y have factors of their own");
    }

    private static void RotationOverLifetimeTurnsAParticle()
    {
        var system = NewSystem(0f, 10f);
        var rotation = system.rotationOverLifetime;
        (rotation.enabled, rotation.x, rotation.y, rotation.z) = (true, Mathf.PI / 2f, Mathf.PI, Mathf.PI * 2f);
        var alone = StepOne(system, 0.5f).rotation3D;
        Expect.That(Close(alone, new Vector3(0f, 0f, 180f)), $"without separate axes only z turns, in radians a second, got {alone}");
        rotation.separateAxes = true;
        system.Step(0.5f);
        var each = Particles(system)[0].rotation3D;
        Expect.That(Close(each, new Vector3(45f, 90f, 360f)), $"separate axes turn each by its curve, got {each}");
    }

    private static void DisabledModulesMoveNothing()
    {
        var system = NewSystem(0f, 10f);
        var (velocity, force, rotation) = (system.velocityOverLifetime, system.forceOverLifetime, system.rotationOverLifetime);
        var noise = system.noise;
        (velocity.x, velocity.speedModifier, force.x, rotation.z, noise.strength) = (1f, 2f, 1f, 1f, 1f);
        var particle = StepOne(system, 0.5f);
        ExpectMotion(particle, Vector3.zero, Vector3.zero, "disabled modules");
        Expect.That(particle.rotation3D == Vector3.zero, $"a disabled rotation module turns nothing, got {particle.rotation3D}");
    }

    private static void EnableUnsimulated(ParticleSystem system)
    {
        var (trails, data, inherit) = (system.trails, system.customData, system.inheritVelocity);
        var (external, limit, velocity) = (system.externalForces, system.limitVelocityOverLifetime, system.velocityOverLifetime);
        (trails.enabled, data.enabled, inherit.enabled) = (true, true, true);
        (external.enabled, limit.enabled, velocity.enabled) = (true, true, true);
    }

    private static void UnsimulatedModulesAreEachLoggedOnce()
    {
        var system = NewSystem(0f, 10f);
        EnableUnsimulated(system);
        var velocity = system.velocityOverLifetime;
        velocity.radial = 1f;
        var warnings = AnimationTests.Warnings(() =>
        {
            system.Step(0.5f);
            system.Step(0.5f);
        });
        string[] names = ["trails", "custom data", "inherit velocity", "external forces", "limit velocity", "orbital, offset and radial"];
        foreach (var name in names) Expect.Equal(1, warnings.Count(w => w.Contains(name)), $"an enabled module is logged once: {name}");
        Expect.Equal(names.Length, warnings.Count, "one line for each unsimulated module");
    }

    private static void ModulesThatAreOffOrSimulatedLogNothing()
    {
        var off = NewSystem(0f, 10f);
        var orbit = off.velocityOverLifetime;
        orbit.orbitalX = 1f;
        var simulated = NewSystem(0f, 10f);
        var (velocity, sheet, noise) = (simulated.velocityOverLifetime, simulated.textureSheetAnimation, simulated.noise);
        var (force, rotation) = (simulated.forceOverLifetime, simulated.rotationOverLifetime);
        (velocity.enabled, sheet.enabled, noise.enabled, force.enabled, rotation.enabled) = (true, true, true, true, true);
        var warnings = AnimationTests.Warnings(() =>
        {
            off.Step(0.5f);
            simulated.Step(0.5f);
        });
        Expect.Equal(0, warnings.Count, "modules that are off or simulated log nothing");
    }

    private static void ALogHandlerMayClearDuringAPrewarm()
    {
        var system = NewSystem(0f, 100f);
        var (main, emission) = (system.main, system.emission);
        main.prewarm = true;
        emission.rateOverDistance = 1f;
        system.SetParticles([Moving(1f), Moving(1f), Moving(1f)]);
        void Clear(string condition, string stackTrace, LogType type) => system.Clear();
        Application.logMessageReceivedThreaded += Clear;
        try { system.Play(); }
        finally { Application.logMessageReceivedThreaded -= Clear; }
        Expect.Equal(0, system.particleCount, "particles a log handler cleared during the prewarm stay gone");
    }

    /// <summary>The settings of the END YEAR button's <c>EndTurnParticle</c> system that move its particles.</summary>
    private static ParticleSystem EndTurn()
    {
        var system = NewSystem(55f, 1f);
        SetCycle(system, 1f, true);
        var (main, shape, size) = (system.main, system.shape, system.sizeOverLifetime);
        (main.prewarm, main.maxParticles) = (true, 700);
        main.startLifetime = new ParticleSystem.MinMaxCurve(2f, 5f);
        main.startSize = new ParticleSystem.MinMaxCurve(6f, 7f);
        (shape.enabled, shape.shapeType, shape.scale) = (true, ParticleSystemShapeType.Box, new Vector3(2f, 0f, 0f));
        (size.enabled, size.size) = (true, new ParticleSystem.MinMaxCurve(1f, AnimationCurve.Linear(0f, 1f, 1f, 0f)));
        var (velocity, noise) = (system.velocityOverLifetime, system.noise);
        (velocity.enabled, velocity.x, velocity.y) = (true, new ParticleSystem.MinMaxCurve(-30f, 30f), new ParticleSystem.MinMaxCurve(-8f, 8f));
        (noise.enabled, noise.strength, noise.frequency, noise.octaveCount) = (true, 0.04f, 0.7f, 2);
        return system;
    }

    private static void TheEndTurnSettingsStayInTheirBounds()
    {
        var system = EndTurn();
        system.Play();
        Expect.That(system.particleCount > 0, "the END YEAR system has live particles after its prewarm");
        for (var i = 0; i < 100; i++)
        {
            Expect.That(system.particleCount <= 700, $"the END YEAR system holds at most 700, got {system.particleCount}");
            foreach (var particle in Particles(system)) ExpectInEndTurnBounds(particle);
            system.Step(0.1f);
        }
    }

    private static void ExpectInEndTurnBounds(ParticleSystem.Particle particle)
    {
        // Noise of strength 0.04 is damped by the frequency 0.7.
        const float noise = 0.04f / 0.7f;
        var age = particle.startLifetime - particle.remainingLifetime;
        var at = particle.position;
        Expect.That(IsFinite(at), "an END YEAR position is finite");
        Expect.That(MathF.Abs(at.x) <= 1f + (30f + noise) * age + 0.01f, $"END YEAR x stays in bounds, got {at.x} at {age} s");
        Expect.That(MathF.Abs(at.y) <= (8f + noise) * age + 0.01f, $"END YEAR y stays in bounds, got {at.y} at {age} s");
        Expect.That(MathF.Abs(at.z) <= noise * age + 0.01f, $"END YEAR z stays in bounds, got {at.z} at {age} s");
    }
}
