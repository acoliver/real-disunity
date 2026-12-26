using UnityEngine;

internal static partial class ParticleDrawingTests
{
    private static void MoreThanSixteenThousandParticlesDraw()
    {
        NewCamera();
        var system = NewSystem();
        var main = system.main;
        main.maxParticles = 16_385;
        var particles = Enumerable.Range(0, 16_385).Select(_ => At(Vector3.zero, 0.1f)).ToArray();
        system.SetParticles(particles);
        Frame();
        Expect.Equal(65_540, Drawn(system).vertices.Length, "16,385 particles each draw four vertices");
    }

    private static void PerspectiveLimitsUseFieldOfView()
    {
        var camera = NewCamera();
        camera.orthographic = false;
        var system = With(At(Vector3.zero));
        var renderer = RendererOf(system);
        renderer.maxParticleSize = 0.1f;
        foreach (var (fieldOfView, expectedHalfSize) in new[] { (60f, 0.5773503f), (90f, 1f) })
        {
            camera.fieldOfView = fieldOfView;
            Frame();
            ExpectPoints(Square(Vector3.zero, expectedHalfSize), WorldVertices(system),
                $"a {fieldOfView} degree view limits by its perspective height");
        }
    }

    private static void SizeLimitsIncludeObjectScale()
    {
        NewCamera();
        var system = With(At(Vector3.zero));
        system.transform.localScale = new Vector3(2f, 2f, 2f);
        RendererOf(system).maxParticleSize = 0.1f;
        Frame();
        ExpectPoints(Square(Vector3.zero, 0.5f), WorldVertices(system),
            "the size limit applies after hierarchy scale");
    }

    private static void LimitedSizeAlsoLimitsThePivot()
    {
        NewCamera();
        var system = With(At(Vector3.zero));
        var renderer = RendererOf(system);
        renderer.maxParticleSize = 0.1f;
        renderer.pivot = new Vector3(0.5f, 0f, 0f);
        Frame();
        ExpectPoints(Square(new Vector3(0.5f, 0f, 0f), 0.5f), WorldVertices(system),
            "the pivot uses the limited particle size");
    }

    private static void RollOffUsesCameraFacingAxes()
    {
        var camera = NewCamera();
        var system = With(At(Vector3.zero));
        var renderer = RendererOf(system);
        renderer.allowRoll = false;
        camera.transform.rotation = Quaternion.Euler(0f, 90f, 0f);
        Frame();
        ExpectPoints(Quad(Vector3.zero, new Vector3(0f, 0f, -1f), Vector3.up), WorldVertices(system),
            "a yawed camera has a camera-facing upright quad");
        camera.transform.rotation = Quaternion.Euler(30f, 0f, 0f);
        Frame();
        var right = Vector3.right;
        var forward = camera.transform.forward;
        var up = Vector3.Cross(forward, right).normalized;
        ExpectPoints(Quad(Vector3.zero, right, up), WorldVertices(system), "a pitched camera keeps world-horizontal right");
        camera.transform.rotation = Quaternion.Euler(90f, 0f, 0f);
        Frame();
        ExpectPoints(Quad(Vector3.zero, Vector3.right, new Vector3(0f, 0f, 1f)), WorldVertices(system),
            "a camera looking straight down has a finite upright quad");
    }

    private static void UnsupportedAlignmentIsLoggedOnce()
    {
        NewCamera();
        foreach (var alignment in new[] { ParticleSystemRenderSpace.Velocity, ParticleSystemRenderSpace.Facing })
        {
            var system = With(At(Vector3.zero));
            var particle = At(Vector3.zero);
            particle.velocity = Vector3.right;
            system.SetParticles([particle]);
            var renderer = RendererOf(system);
            renderer.alignment = alignment;
            var warnings = AnimationTests.Warnings(() =>
            {
                Frame();
                Frame();
            });
            Expect.Equal(1, warnings.Count(w => w.Contains("alignment")), $"{alignment} alignment is logged once");
        }
    }

    private static void MaximumWinsWhenTheMinimumIsLarger()
    {
        NewCamera();
        var system = With(At(Vector3.zero, 2f));
        var renderer = RendererOf(system);
        renderer.minParticleSize = 0.3f;
        renderer.maxParticleSize = 0.1f;
        Frame();
        ExpectPoints(Square(Vector3.zero, 0.5f), WorldVertices(system),
            "the maximum size wins when the minimum is larger");
    }

    private static void RotationOnOtherAxesWarnsOnce()
    {
        NewCamera();
        var particle = At(Vector3.zero);
        particle.rotation3D = new Vector3(30f, 0f, 0f);
        var system = With(particle);
        var warnings = AnimationTests.Warnings(() =>
        {
            Frame();
            Frame();
        });
        Expect.Equal(1, warnings.Count(w => w.Contains("rotation on the x or y axis")), "unsupported particle axes warn once");

        particle.rotation3D = new Vector3(0f, 0f, 30f);
        _ = With(particle);
        warnings = AnimationTests.Warnings(Frame);
        Expect.Equal(0, warnings.Count(w => w.Contains("rotation on the x or y axis")), "z rotation does not warn");
    }

    private static void ParticleNormalFacesCameraUnderNonUniformScale()
    {
        NewCamera();
        var system = With(At(Vector3.zero));
        system.transform.rotation = Quaternion.Euler(0f, 45f, 0f);
        system.transform.localScale = new Vector3(1f, 1f, 4f);
        Frame();
        var matrix = system.transform.localToWorldMatrix;
        var worldNormal = matrix.inverse.transpose.MultiplyVector(Drawn(system).normals[0]).normalized;
        Expect.That((worldNormal - new Vector3(0f, 0f, -1f)).magnitude < 1e-3f,
            $"the inverse-transformed mesh normal faces the camera, got {worldNormal}");
    }
}
