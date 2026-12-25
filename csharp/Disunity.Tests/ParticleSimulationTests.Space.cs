using UnityEngine;

/// <summary>Where a particle is stored in local, world and custom simulation space, and which scale acts on it in
/// each scaling mode.</summary>
internal static partial class ParticleSimulationTests
{
    private static void RunSpaceTests()
    {
        Action[] spaces =
        [
            LocalParticlesMoveWithTheObject, WorldParticlesStayAndBirthsFollowTheObject, WorldBirthsAreScaledThenTurned,
            CustomSpaceIsWorldAndLoggedOnce, TheScalingModeChoosesTheParticleScale, ScalingModesActOnWorldBirths,
            ScalingModesLeaveLocalBirthsToDrawing, AScaleOfZeroInTheWorldStaysFinite,
        ];
        InWorlds(spaces);
        Console.WriteLine("PASS: particles are stored in the system's simulation space and scaled by its scaling mode");
    }

    /// <summary>A system without a shape, start speed 2, in the given space.</summary>
    private static ParticleSystem InSpace(ParticleSystemSimulationSpace space)
    {
        var system = NewSystem(0f, 10f);
        var main = system.main;
        main.startSpeed = 2f;
        main.simulationSpace = space;
        return system;
    }

    /// <summary>A system under a parent of scale 2, itself of scale 3 at world (2, 0, 0), whose particles are born
    /// one along x in the shape's space and leave upward at speed 1.</summary>
    private static ParticleSystem UnderScaledParent(ParticleSystemScalingMode mode, ParticleSystemSimulationSpace space)
    {
        var system = InSpace(space);
        var (main, shape) = (system.main, system.shape);
        main.startSpeed = 1f;
        main.scalingMode = mode;
        shape.enabled = true;
        shape.shapeType = ParticleSystemShapeType.SingleSidedEdge;
        shape.radius = 0f;
        shape.position = new Vector3(1f, 0f, 0f);
        var parent = new GameObject("parent").transform;
        parent.localScale = new Vector3(2f, 2f, 2f);
        system.transform.SetParent(parent, false);
        system.transform.localPosition = new Vector3(1f, 0f, 0f);
        system.transform.localScale = new Vector3(3f, 3f, 3f);
        return system;
    }

    private static void ExpectBirth(ParticleSystem system, Vector3 position, Vector3 velocity, string what)
    {
        system.Clear();
        system.Emit(1);
        var particle = Particles(system)[0];
        Expect.That(Close(particle.position, position), $"{what}: position, expected {position}, got {particle.position}");
        Expect.That(Close(particle.velocity, velocity), $"{what}: velocity, expected {velocity}, got {particle.velocity}");
        Expect.Near(1f, particle.startSize, $"{what}: the start size is unscaled");
        Expect.Near(1f, particle.GetCurrentSize(system), $"{what}: the current size is unscaled");
    }

    private static void LocalParticlesMoveWithTheObject()
    {
        var system = InSpace(ParticleSystemSimulationSpace.Local);
        system.transform.position = new Vector3(5f, 0f, 0f);
        system.transform.rotation = Quaternion.Euler(0f, 90f, 0f);
        ExpectBirth(system, Vector3.zero, new Vector3(0f, 0f, 2f), "a local birth ignores where the object is");
        system.transform.position = new Vector3(0f, 7f, 0f);
        var moved = Particles(system)[0].position;
        Expect.That(moved == Vector3.zero, $"a local particle keeps its place relative to the moved object, got {moved}");
    }

    private static void WorldParticlesStayAndBirthsFollowTheObject()
    {
        var system = InSpace(ParticleSystemSimulationSpace.World);
        system.transform.position = new Vector3(5f, 0f, 0f);
        system.Emit(1);
        system.transform.position = new Vector3(0f, 7f, 0f);
        system.transform.rotation = Quaternion.Euler(0f, 90f, 0f);
        system.Emit(1);
        var particles = Particles(system);
        Expect.That(Close(particles[0].position, new Vector3(5f, 0f, 0f)), $"a live world particle stays, got {particles[0].position}");
        Expect.That(Close(particles[0].velocity, new Vector3(0f, 0f, 2f)), $"a live world particle keeps its velocity, got {particles[0].velocity}");
        Expect.That(Close(particles[1].position, new Vector3(0f, 7f, 0f)), $"a birth is at the object's new place, got {particles[1].position}");
        Expect.That(Close(particles[1].velocity, new Vector3(2f, 0f, 0f)), $"a birth takes the object's rotation, got {particles[1].velocity}");
        system.Step(0.5f);
        var later = Particles(system)[1].position;
        Expect.That(Close(later, new Vector3(1f, 7f, 0f)), $"a world particle moves along its world velocity, got {later}");
    }

    private static void WorldBirthsAreScaledThenTurned()
    {
        var system = UnderScaledParent(ParticleSystemScalingMode.Local, ParticleSystemSimulationSpace.World);
        system.transform.localScale = new Vector3(3f, 1f, 1f);
        system.transform.localRotation = Quaternion.Euler(0f, 0f, 90f);
        ExpectBirth(system, new Vector3(2f, 3f, 0f), new Vector3(-1f, 0f, 0f), "a world birth is scaled in the object's axes and then turned");
    }

    private static void CustomSpaceIsWorldAndLoggedOnce()
    {
        var system = InSpace(ParticleSystemSimulationSpace.Custom);
        system.transform.position = new Vector3(5f, 0f, 0f);
        var warnings = AnimationTests.Warnings(() =>
        {
            ExpectBirth(system, new Vector3(5f, 0f, 0f), new Vector3(0f, 0f, 2f), "a custom space birth is a world birth");
            system.Emit(3);
        });
        Expect.Equal(1, warnings.Count(w => w.Contains("custom simulation space")), "a custom simulation space is logged once");
        var world = InSpace(ParticleSystemSimulationSpace.World);
        var quiet = AnimationTests.Warnings(() => world.Emit(1));
        Expect.Equal(0, quiet.Count, "world space logs nothing");
    }

    private static void TheScalingModeChoosesTheParticleScale()
    {
        var expected = new (ParticleSystemScalingMode Mode, float Scale)[]
        {
            (ParticleSystemScalingMode.Hierarchy, 6f), (ParticleSystemScalingMode.Local, 3f), (ParticleSystemScalingMode.Shape, 1f),
        };
        foreach (var (mode, scale) in expected)
        {
            var actual = UnderScaledParent(mode, ParticleSystemSimulationSpace.Local).ParticleScale;
            Expect.That(Close(actual, new Vector3(scale, scale, scale)), $"the particle scale of {mode} is {scale}, got {actual}");
        }
    }

    private static void ScalingModesActOnWorldBirths()
    {
        const ParticleSystemSimulationSpace world = ParticleSystemSimulationSpace.World;
        ExpectBirth(UnderScaledParent(ParticleSystemScalingMode.Hierarchy, world), new Vector3(8f, 0f, 0f), new Vector3(0f, 6f, 0f),
            "hierarchy scaling uses the whole scale in the world");
        ExpectBirth(UnderScaledParent(ParticleSystemScalingMode.Local, world), new Vector3(5f, 0f, 0f), new Vector3(0f, 3f, 0f),
            "local scaling uses the object's own scale in the world");
        ExpectBirth(UnderScaledParent(ParticleSystemScalingMode.Shape, world), new Vector3(8f, 0f, 0f), new Vector3(0f, 1f, 0f),
            "shape scaling scales only the place of a world birth");
    }

    private static void ScalingModesLeaveLocalBirthsToDrawing()
    {
        const ParticleSystemSimulationSpace local = ParticleSystemSimulationSpace.Local;
        ExpectBirth(UnderScaledParent(ParticleSystemScalingMode.Hierarchy, local), new Vector3(1f, 0f, 0f), Vector3.up,
            "hierarchy scaling stores a local birth unscaled");
        ExpectBirth(UnderScaledParent(ParticleSystemScalingMode.Local, local), new Vector3(1f, 0f, 0f), Vector3.up,
            "local scaling stores a local birth unscaled");
        ExpectBirth(UnderScaledParent(ParticleSystemScalingMode.Shape, local), new Vector3(6f, 0f, 0f), Vector3.up,
            "shape scaling scales the place of a local birth, which drawing does not");
    }

    private static void AScaleOfZeroInTheWorldStaysFinite()
    {
        var system = UnderScaledParent(ParticleSystemScalingMode.Hierarchy, ParticleSystemSimulationSpace.World);
        system.transform.parent!.localScale = Vector3.zero;
        ExpectBirth(system, Vector3.zero, Vector3.zero, "a whole scale of 0 gives finite values at the parent");
    }
}
