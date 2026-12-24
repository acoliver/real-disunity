using Disunity.Hosting;
using UnityEngine;

/// <summary>The billboard mesh a particle system builds each frame: one quad a particle in emission order, facing
/// its camera, placed so that the object's matrix puts it where the particle is.</summary>
internal static partial class ParticleDrawingTests
{
    [ManagedTest("ParticleDrawingTests.Run", Library = LibraryUse.Before, InFullRun = true, Order = 285)]
    public static void Run()
    {
        Action[] billboards =
        [
            AQuadFacesTheCamera, AQuadFollowsATurnedCamera, RotationTurnsTheQuad, ThePivotMovesTheQuad,
            QuadsAreInEmissionOrder, TheAlignmentChoosesTheAxes, AParticleWithoutDirectionStaysFinite,
            SizeLimitsFollowTheView, PerspectiveLimitsUseFieldOfView, SizeLimitsIncludeObjectScale,
            LimitedSizeAlsoLimitsThePivot, RollOffUsesCameraFacingAxes, UnsupportedAlignmentIsLoggedOnce,
            MaximumWinsWhenTheMinimumIsLarger, RotationOnOtherAxesWarnsOnce, ParticleNormalFacesCameraUnderNonUniformScale,
        ];
        Action[] placement =
        [
            ALocalParticleFollowsTheObject, AWorldParticleStaysInPlace, ScalingModesSizeTheQuad,
            AZeroScaleDrawsNothing,
        ];
        Action[] meshes =
        [
            OnlyLiveParticlesHaveAMesh, ARendererThatDoesNotShowHasNoMesh, SystemsAndClonesHaveTheirOwnMesh,
            ADestroyedSystemLeavesNoMesh, TheMeshCastsTheShadow, MoreThanSixteenThousandParticlesDraw,
        ];
        Action[] choices = [TheMainCameraIsFaced, AnotherViewIsLoggedOnlyWhenItShowsParticles, WhatIsNotDrawnIsLoggedOnce];
        InWorlds(billboards);
        Console.WriteLine("PASS: particle billboards face their camera with rotation, pivot, colour and size limits");
        InWorlds(placement);
        Console.WriteLine("PASS: particle billboards are placed in both simulation spaces and all scaling modes");
        InWorlds(meshes);
        Console.WriteLine("PASS: each particle system has a mesh of its own while it has particles to show");
        InWorlds(choices);
        Console.WriteLine("PASS: particle billboards face the main camera and log what is not drawn once");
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

    /// <summary>An orthographic camera 10 units high at z -10 that looks along +z.</summary>
    private static Camera NewCamera()
    {
        var camera = new GameObject("camera").AddComponent<Camera>();
        camera.orthographic = true;
        camera.orthographicSize = 5f;
        camera.transform.position = new Vector3(0f, 0f, -10f);
        return camera;
    }

    private static ParticleSystem NewSystem()
    {
        var system = new GameObject("particles").AddComponent<ParticleSystem>();
        var (emission, shape) = (system.emission, system.shape);
        emission.enabled = false;
        shape.enabled = false;
        return system;
    }

    private static ParticleSystem.Particle At(Vector3 position, float size = 2f) => new()
    {
        startLifetime = 100f, remainingLifetime = 100f, position = position, startSize = size,
    };

    private static ParticleSystem With(params ParticleSystem.Particle[] particles)
    {
        var system = NewSystem();
        system.SetParticles(particles);
        return system;
    }

    private static ParticleSystemRenderer RendererOf(ParticleSystem system) => system.GetComponent<ParticleSystemRenderer>()!;

    private static void Frame() => DisunityHost.Step(0.001f);

    private static Mesh Drawn(ParticleSystem system)
    {
        var mesh = RendererOf(system).DrawnMesh;
        Expect.That(mesh is not null, "the system has a mesh after the frame");
        return mesh!;
    }

    /// <summary>The mesh's vertices where the object's matrix puts them.</summary>
    private static Vector3[] WorldVertices(ParticleSystem system)
    {
        var matrix = system.transform.localToWorldMatrix;
        return Drawn(system).vertices.Select(matrix.MultiplyPoint3x4).ToArray();
    }

    private static void ExpectPoints(Vector3[] expected, Vector3[] actual, string what)
    {
        Expect.Equal(expected.Length, actual.Length, $"{what}: the vertex count");
        for (var i = 0; i < expected.Length; i++)
            Expect.That((expected[i] - actual[i]).magnitude < 1e-3f, $"{what}: vertex {i}, expected {expected[i]}, got {actual[i]}");
    }

    /// <summary>The corners of a quad around <paramref name="centre"/> in the order bottom left, top left, top right,
    /// bottom right.</summary>
    private static Vector3[] Quad(Vector3 centre, Vector3 right, Vector3 up) =>
        [centre - right - up, centre - right + up, centre + right + up, centre + right - up];

    private static Vector3[] Square(Vector3 centre, float half) => Quad(centre, new Vector3(half, 0f, 0f), new Vector3(0f, half, 0f));

    private static void AQuadFacesTheCamera()
    {
        NewCamera();
        var particle = At(new Vector3(1f, 2f, 0f));
        particle.startColor = new Color32(10, 20, 30, 40);
        var system = With(particle);
        Frame();
        ExpectPoints(Square(new Vector3(1f, 2f, 0f), 1f), WorldVertices(system), "a billboard");
        var mesh = Drawn(system);
        Expect.Sequence(Enumerable.Repeat(new Color32(10, 20, 30, 40), 4), mesh.colors32, "every corner has the particle's colour");
        Expect.Sequence([new Vector2(0f, 0f), new Vector2(0f, 1f), new Vector2(1f, 1f), new Vector2(1f, 0f)], mesh.uv,
            "the texture covers the quad");
        Expect.Sequence([0, 1, 2, 0, 2, 3], mesh.triangles, "two triangles wound clockwise toward the camera");
        ExpectPoints(Enumerable.Repeat(new Vector3(0f, 0f, -1f), 4).ToArray(), mesh.normals, "the normals face the camera");
    }

    private static void AQuadFollowsATurnedCamera()
    {
        var camera = NewCamera();
        camera.transform.position = new Vector3(-10f, 0f, 0f);
        camera.transform.rotation = Quaternion.Euler(0f, 90f, 0f);
        var system = With(At(Vector3.zero));
        Frame();
        ExpectPoints(Quad(Vector3.zero, new Vector3(0f, 0f, -1f), Vector3.up), WorldVertices(system), "a camera along +x");
    }

    private static void RotationTurnsTheQuad()
    {
        NewCamera();
        var particle = At(Vector3.zero);
        particle.rotation = 90f;
        var system = With(particle);
        Frame();
        ExpectPoints(Quad(Vector3.zero, Vector3.up, Vector3.left), WorldVertices(system),
            "a rotation turns the quad as a z rotation turns a transform");
    }

    private static void ThePivotMovesTheQuad()
    {
        NewCamera();
        var system = With(At(Vector3.zero));
        RendererOf(system).pivot = new Vector3(0.5f, -1f, 0f);
        Frame();
        ExpectPoints(Square(new Vector3(1f, -2f, 0f), 1f), WorldVertices(system), "the pivot is in particle sizes");
    }

    private static void QuadsAreInEmissionOrder()
    {
        NewCamera();
        var system = With(At(new Vector3(0f, 0f, 1f)), At(new Vector3(0.5f, 0f, -1f)));
        Frame();
        var expected = Square(new Vector3(0f, 0f, 1f), 1f).Concat(Square(new Vector3(0.5f, 0f, -1f), 1f)).ToArray();
        ExpectPoints(expected, WorldVertices(system), "the particles' own order");
        Expect.Sequence([0, 1, 2, 0, 2, 3, 4, 5, 6, 4, 6, 7], Drawn(system).triangles, "the triangles keep that order");
    }

    private static void TheAlignmentChoosesTheAxes()
    {
        var camera = NewCamera();
        camera.transform.rotation = Quaternion.Euler(0f, 0f, 90f);
        var system = With(At(Vector3.zero));
        var renderer = RendererOf(system);
        system.transform.rotation = Quaternion.Euler(0f, 90f, 0f);
        Frame();
        ExpectPoints(Quad(Vector3.zero, Vector3.up, Vector3.left), WorldVertices(system), "view alignment follows the camera's roll");
        renderer.allowRoll = false;
        Frame();
        ExpectPoints(Square(Vector3.zero, 1f), WorldVertices(system), "without roll the quad stays upright");
        renderer.alignment = ParticleSystemRenderSpace.World;
        Frame();
        ExpectPoints(Square(Vector3.zero, 1f), WorldVertices(system), "world alignment uses the world axes");
        renderer.alignment = ParticleSystemRenderSpace.Local;
        Frame();
        ExpectPoints(Quad(Vector3.zero, new Vector3(0f, 0f, -1f), Vector3.up), WorldVertices(system), "local alignment uses the object's axes");
    }

    private static void AParticleWithoutDirectionStaysFinite()
    {
        NewCamera();
        var system = With(At(Vector3.zero));
        RendererOf(system).alignment = ParticleSystemRenderSpace.Velocity;
        Frame();
        ExpectPoints(Square(Vector3.zero, 1f), WorldVertices(system), "a particle at rest faces the view");
    }

    private static void SizeLimitsFollowTheView()
    {
        NewCamera();
        var system = With(At(Vector3.zero));
        var renderer = RendererOf(system);
        renderer.maxParticleSize = 0.1f;
        Frame();
        ExpectPoints(Square(Vector3.zero, 0.5f), WorldVertices(system), "a tenth of a view 10 high is the largest size");
        renderer.maxParticleSize = 0.5f;
        renderer.minParticleSize = 0.3f;
        Frame();
        ExpectPoints(Square(Vector3.zero, 1.5f), WorldVertices(system), "three tenths of the view is the smallest size");
    }

    private static ParticleSystem Placed(ParticleSystemSimulationSpace space)
    {
        NewCamera();
        var system = With(At(new Vector3(1f, 0f, 0f), 1f));
        var main = system.main;
        main.simulationSpace = space;
        system.transform.position = new Vector3(2f, 1f, 0f);
        system.transform.rotation = Quaternion.Euler(0f, 0f, 90f);
        system.transform.localScale = new Vector3(2f, 2f, 2f);
        Frame();
        return system;
    }

    private static void ALocalParticleFollowsTheObject()
    {
        var system = Placed(ParticleSystemSimulationSpace.Local);
        ExpectPoints(Square(new Vector3(2f, 3f, 0f), 1f), WorldVertices(system), "a local particle is scaled, turned and moved");
    }

    private static void AWorldParticleStaysInPlace()
    {
        var system = Placed(ParticleSystemSimulationSpace.World);
        ExpectPoints(Square(new Vector3(1f, 0f, 0f), 1f), WorldVertices(system), "a world particle keeps its place and is scaled");
    }

    private static void ScalingModesSizeTheQuad()
    {
        NewCamera();
        var system = With(At(new Vector3(0.5f, 0f, 0f), 0.5f));
        var parent = new GameObject("parent").transform;
        parent.localScale = new Vector3(2f, 2f, 2f);
        system.transform.SetParent(parent, false);
        system.transform.localScale = new Vector3(3f, 3f, 3f);
        var main = system.main;
        foreach (var (mode, scale) in new[]
        {
            (ParticleSystemScalingMode.Hierarchy, 6f), (ParticleSystemScalingMode.Local, 3f), (ParticleSystemScalingMode.Shape, 1f),
        })
        {
            main.scalingMode = mode;
            main.simulationSpace = ParticleSystemSimulationSpace.Local;
            Frame();
            ExpectPoints(Square(new Vector3(0.5f * scale, 0f, 0f), 0.25f * scale), WorldVertices(system), $"{mode} in local space");
            main.simulationSpace = ParticleSystemSimulationSpace.World;
            Frame();
            ExpectPoints(Square(new Vector3(0.5f, 0f, 0f), 0.25f * scale), WorldVertices(system), $"{mode} in world space");
        }
    }

    private static void AZeroScaleDrawsNothing()
    {
        NewCamera();
        var system = With(At(Vector3.zero));
        system.transform.localScale = new Vector3(0f, 1f, 1f);
        var warnings = AnimationTests.Warnings(() =>
        {
            Frame();
            Frame();
        });
        Expect.That(RendererOf(system).DrawnMesh is null, "a matrix without an inverse draws nothing");
        Expect.Equal(1, warnings.Count(w => w.Contains("scale of 0")), "the zero scale is logged once");
    }
}
