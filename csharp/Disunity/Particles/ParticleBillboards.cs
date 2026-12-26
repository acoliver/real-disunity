namespace UnityEngine;

/// <summary>Builds the camera-facing quad mesh that the native renderer lists this frame.</summary>
internal static class ParticleBillboards
{
    private static readonly Vector2[] Uvs = [new(0, 0), new(0, 1), new(1, 1), new(1, 0)];
    private static readonly Vector3[] Corners = [new(-1, -1, 0), new(-1, 1, 0), new(1, 1, 0), new(1, -1, 0)];
    private static readonly int[] QuadIndices = [0, 1, 2, 0, 2, 3];

    public static void Build(ParticleSystem system, ParticleSystemRenderer renderer, Camera? camera)
    {
        system.WarnUnsupportedDrawing(renderer);
        if (renderer.renderMode != ParticleSystemRenderMode.Billboard || system.particleCount == 0)
        {
            renderer.SetDrawnMesh(null);
            return;
        }
        var matrix = renderer.localToWorldMatrix;
        var scale = system.transform.lossyScale;
        if (scale.x == 0f || scale.y == 0f || scale.z == 0f)
        {
            system.WarnZeroScale();
            renderer.SetDrawnMesh(null);
            return;
        }
        var particles = new ParticleSystem.Particle[system.particleCount];
        var count = system.GetParticles(particles);
        system.WarnUnsupportedRotation3D(particles.Take(count).Any(particle => particle.rotation3D.x != 0f || particle.rotation3D.y != 0f));
        var vertices = new Vector3[count * 4];
        var colors = new Color32[count * 4];
        var uvs = new Vector2[count * 4];
        var indices = new int[count * 6];
        var frame = new BillboardFrame(system, renderer, matrix, MakeAxes(system, renderer, camera), ModeScale(system), camera);
        var data = new BillboardData(vertices, colors, uvs, indices);
        for (var i = 0; i < count; i++) AddParticle(frame, particles[i], i, data);
        var mesh = renderer.GetOrCreateMesh(system);
        mesh.Clear();
        mesh.vertices = vertices;
        mesh.colors32 = colors;
        mesh.uv = uvs;
        mesh.triangles = indices;
        mesh.normals = Enumerable.Repeat(matrix.transpose.MultiplyVector(-frame.Axes.Forward).normalized, vertices.Length).ToArray();
        mesh.RecalculateBounds();
        renderer.SetDrawnMesh(mesh);
    }

    private static void AddParticle(BillboardFrame frame, ParticleSystem.Particle particle, int index, BillboardData data)
    {
        var system = frame.System;
        var renderer = frame.Renderer;
        var axes = frame.Axes;
        var modeScale = frame.ModeScale;
        var worldPosition = system.main.simulationSpace == ParticleSystemSimulationSpace.Local
            ? system.transform.position + system.transform.rotation * Vector3.Scale(particle.position, modeScale)
            : particle.position;
        var size = Vector3.Scale(particle.GetCurrentSize3D(system), modeScale);
        var viewScale = ViewScale(frame.Camera, worldPosition, size, renderer);
        var right = axes.Right * size.x * viewScale;
        var up = axes.Up * size.y * viewScale;
        var rotation = particle.rotation * (MathF.PI / 180f);
        (right, up) = (right * MathF.Cos(rotation) + up * MathF.Sin(rotation),
            up * MathF.Cos(rotation) - right * MathF.Sin(rotation));
        var pivot = Vector3.Scale(renderer.pivot, size) * viewScale;
        var centre = worldPosition + axes.Right * pivot.x + axes.Up * pivot.y;
        var inverse = frame.Matrix.inverse;
        var color = particle.GetCurrentColor(system);
        for (var corner = 0; corner < 4; corner++)
        {
            var world = centre + right * Corners[corner].x * 0.5f + up * Corners[corner].y * 0.5f;
            data.Vertices[index * 4 + corner] = inverse.MultiplyPoint3x4(world);
            data.Colors[index * 4 + corner] = color;
            data.Uvs[index * 4 + corner] = Uvs[corner];
        }
        for (var tri = 0; tri < 6; tri++) data.Indices[index * 6 + tri] = index * 4 + QuadIndices[tri];
    }

    private static float ViewScale(Camera? camera, Vector3 position, Vector3 size, ParticleSystemRenderer renderer)
    {
        if (camera is null) return 1f;
        var distance = MathF.Abs(camera.WorldToScreenPoint(position).z);
        var height = camera.orthographic ? camera.orthographicSize * 2f
            : 2f * distance * MathF.Tan(camera.fieldOfView * (MathF.PI / 360f));
        if (!(height > 0f) || !float.IsFinite(height)) return 1f;
        var length = MathF.Max(MathF.Abs(size.x), MathF.Abs(size.y));
        if (!(length > 0f)) return 1f;
        var fraction = MathF.Min(MathF.Max(length / height, renderer.minParticleSize), renderer.maxParticleSize);
        return fraction * height / length;
    }

    private static BillboardAxes MakeAxes(ParticleSystem system, ParticleSystemRenderer renderer, Camera? camera)
    {
        var transform = system.transform;
        return renderer.alignment switch
        {
            ParticleSystemRenderSpace.World => new(Vector3.right, Vector3.up, Vector3.forward),
            ParticleSystemRenderSpace.Local => new(transform.right, transform.up, transform.forward),
            _ when renderer.allowRoll => new(camera?.transform.right ?? Vector3.right,
                camera?.transform.up ?? Vector3.up, camera?.transform.forward ?? Vector3.forward),
            _ => UprightAxes(camera),
        };
    }

    private static BillboardAxes UprightAxes(Camera? camera)
    {
        var forward = (camera?.transform.forward ?? Vector3.forward).normalized;
        var right = Vector3.Cross(Vector3.up, forward).normalized;
        if (right.sqrMagnitude < 1e-6f) right = camera?.transform.right ?? Vector3.right;
        return new(right, Vector3.Cross(forward, right).normalized, forward);
    }

    private static Vector3 ModeScale(ParticleSystem system) => system.main.scalingMode switch
    {
        ParticleSystemScalingMode.Hierarchy => system.transform.lossyScale,
        ParticleSystemScalingMode.Local => system.transform.localScale,
        _ => Vector3.one,
    };

    private readonly record struct BillboardFrame(ParticleSystem System, ParticleSystemRenderer Renderer,
        Matrix4x4 Matrix, BillboardAxes Axes, Vector3 ModeScale, Camera? Camera);

    private sealed record BillboardData(Vector3[] Vertices, Color32[] Colors, Vector2[] Uvs, int[] Indices);

    private readonly record struct BillboardAxes(Vector3 Right, Vector3 Up, Vector3 Forward);
}
