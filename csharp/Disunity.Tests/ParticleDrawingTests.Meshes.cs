using Disunity.Hosting;
using UnityEngine;

/// <summary>When a system has a mesh, which camera it faces and what is logged as not drawn.</summary>
internal static partial class ParticleDrawingTests
{
    private static void OnlyLiveParticlesHaveAMesh()
    {
        NewCamera();
        var system = NewSystem();
        var renderer = RendererOf(system);
        renderer.mesh = new Mesh();
        Frame();
        Expect.That(renderer.DrawnMesh is null, "a system without particles has no mesh");
        Expect.Equal(default(Bounds), renderer.localBounds, "and the zero box");
        system.SetParticles([At(new Vector3(3f, 0f, 0f))]);
        Frame();
        var bounds = renderer.localBounds;
        Expect.That(bounds.min.x <= 2.001f && bounds.max.x >= 3.999f, $"the bounds enclose the particle, got {bounds}");
        var drawn = renderer.DrawnMesh;
        Expect.That(drawn != renderer.mesh, "the drawn mesh is not the assigned one");
        system.Clear();
        Frame();
        Expect.That(renderer.DrawnMesh is null, "a cleared system has no mesh");
        Expect.Equal(default(Bounds), renderer.localBounds, "and the zero box again");
        system.SetParticles([At(new Vector3(3f, 0f, 0f))]);
        Frame();
        Expect.That(ReferenceEquals(renderer.DrawnMesh, drawn), "a system reuses its mesh after becoming empty");
    }

    private static void ARendererThatDoesNotShowHasNoMesh()
    {
        NewCamera();
        var system = With(At(Vector3.zero));
        var renderer = RendererOf(system);
        renderer.enabled = false;
        Frame();
        Expect.That(renderer.DrawnMesh is null, "a disabled renderer");
        renderer.enabled = true;
        renderer.forceRenderingOff = true;
        Frame();
        Expect.That(renderer.DrawnMesh is null, "a renderer forced off");
        renderer.forceRenderingOff = false;
        system.gameObject.SetActive(false);
        Frame();
        Expect.That(renderer.DrawnMesh is null, "an inactive object");
    }

    private static void SystemsAndClonesHaveTheirOwnMesh()
    {
        NewCamera();
        var first = With(At(Vector3.zero));
        var second = With(At(new Vector3(3f, 0f, 0f)));
        Frame();
        Expect.That(Drawn(first) != Drawn(second), "two systems have two meshes");
        ExpectPoints(Square(Vector3.zero, 1f), WorldVertices(first), "the first system's quad");
        ExpectPoints(Square(new Vector3(3f, 0f, 0f), 1f), WorldVertices(second), "the second system's quad");
        var clone = UnityEngine.Object.Instantiate(first.gameObject).GetComponent<ParticleSystem>()!;
        Frame();
        Expect.That(RendererOf(clone).DrawnMesh is null, "a clone starts without particles or mesh");
        clone.SetParticles([At(Vector3.zero)]);
        Frame();
        Expect.That(Drawn(clone) != Drawn(first), "a clone builds its own mesh");
    }

    private static void ADestroyedSystemLeavesNoMesh()
    {
        NewCamera();
        var whole = With(At(Vector3.zero));
        var alone = With(At(Vector3.zero));
        Frame();
        var (first, second) = (Drawn(whole), Drawn(alone));
        var renderer = RendererOf(alone);
        UnityEngine.Object.DestroyImmediate(whole.gameObject);
        UnityEngine.Object.DestroyImmediate(alone);
        Frame();
        Expect.That(!first, "the mesh of a destroyed object is destroyed");
        Expect.That(!second, "the mesh of a destroyed system is destroyed");
        Expect.That(renderer.DrawnMesh is null, "the renderer left behind draws nothing");
    }

    private static void TheMeshCastsTheShadow()
    {
        NewCamera();
        var system = With(At(Vector3.zero));
        var renderer = RendererOf(system);
        Expect.Equal(0UL, SkinMeshOf(renderer), "no mesh casts before the first frame");
        Frame();
        Expect.Equal(Drawn(system).ShadowMeshId, SkinMeshOf(renderer), "the drawn mesh casts the shadow");
        system.Clear();
        Frame();
        Expect.Equal(0UL, SkinMeshOf(renderer), "an empty system casts none");
    }

    private static ulong SkinMeshOf(ParticleSystemRenderer renderer) =>
        DisunityHost.ShadowSources().Single(source => source.renderer == renderer.Handle).skin_mesh;

    private static void TheMainCameraIsFaced()
    {
        var main = NewCamera();
        main.gameObject.tag = "MainCamera";
        var same = NewCamera();
        var system = With(At(Vector3.zero));
        var quiet = AnimationTests.Warnings(Frame);
        Expect.Equal(0, quiet.Count(w => w.Contains("another camera")), "cameras with one view log nothing");
        same.transform.position = new Vector3(-10f, 0f, 0f);
        same.transform.rotation = Quaternion.Euler(0f, 90f, 0f);
        same.depth = 5f;
        var warnings = AnimationTests.Warnings(() =>
        {
            Frame();
            Frame();
        });
        ExpectPoints(Square(Vector3.zero, 1f), WorldVertices(system), "the quad faces the main camera");
        Expect.Equal(1, warnings.Count(w => w.Contains("another camera")), "a second view is logged once");
        main.cullingMask = 0;
        Frame();
        ExpectPoints(Quad(Vector3.zero, new Vector3(0f, 0f, -1f), Vector3.up), WorldVertices(system),
            "a main camera that leaves the layer out is not faced");
    }

    private static void AnotherViewIsLoggedOnlyWhenItShowsParticles()
    {
        NewCamera().gameObject.tag = "MainCamera";
        var other = NewCamera();
        other.transform.position = new Vector3(-10f, 0f, 0f);
        other.transform.rotation = Quaternion.Euler(0f, 90f, 0f);
        other.cullingMask = 0;
        var system = With(At(Vector3.zero));
        Expect.Equal(0, OtherViewWarnings(), "a camera that leaves the layer out logs nothing");
        system.Clear();
        other.cullingMask = ~0;
        Expect.Equal(0, OtherViewWarnings(), "a system without particles logs nothing");
        system.SetParticles([At(Vector3.zero)]);
        Expect.Equal(1, OtherViewWarnings(), "a second view of live particles is logged");
    }

    private static int OtherViewWarnings() => AnimationTests.Warnings(Frame).Count(w => w.Contains("another camera"));

    private static void WhatIsNotDrawnIsLoggedOnce()
    {
        NewCamera();
        var plain = With(At(Vector3.zero));
        RendererOf(plain).vertexStreams = [0, 1, 3, 4];
        Expect.Equal(0, FrameWarnings().Count(w => w.Contains("ParticleSystemRenderer")), "what is drawn logs nothing");
        var other = With(At(Vector3.zero));
        var renderer = RendererOf(other);
        renderer.sortMode = ParticleSystemSortMode.Distance;
        renderer.sortingFudge = 1f;
        renderer.vertexStreams = [0, 1, 3, 4, 5];
        var sheet = other.textureSheetAnimation;
        sheet.enabled = true;
        var warnings = FrameWarnings();
        foreach (var what in new[] { "sort mode", "vertex stream" })
            Expect.Equal(1, warnings.Count(w => w.Contains(what)), $"{what} is logged once");
        Expect.Equal(0, warnings.Count(w => w.Contains("texture sheet") || w.Contains("sorting fudge")),
            "supported texture sheets and sorting fudge log nothing");
        renderer.renderMode = ParticleSystemRenderMode.Stretch;
        Expect.Equal(1, FrameWarnings().Count(w => w.Contains("render mode")), "a mode that is not drawn is logged once");
        Expect.That(renderer.DrawnMesh is null, "and draws nothing");
        renderer.renderMode = ParticleSystemRenderMode.None;
        Expect.Equal(0, FrameWarnings().Count, "the None mode draws nothing without a log");
    }

    private static List<string> FrameWarnings() => [.. AnimationTests.Warnings(() =>
    {
        Frame();
        Frame();
    })];
}
