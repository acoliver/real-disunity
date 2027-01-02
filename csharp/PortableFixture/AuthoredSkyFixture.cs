using System.Runtime.CompilerServices;
using System.Runtime.InteropServices;
using Disunity.Hosting;
using UnityEngine;
using UnityEngine.Experimental.Rendering;
using UnityEngine.Rendering;

namespace PortableFixture;

internal static unsafe class AuthoredSkyFixture
{
    internal static void Start(string kind, string requestPath)
    {
        if (kind != "portable-authored-sky-v1") return;
        var directory = Path.GetDirectoryName(Path.GetFullPath(requestPath))!;
        var options = new SceneLoadOptions(typeof(AuthoredSkyFixture).Assembly, _ => [])
        {
            Assemblies = _ => typeof(AuthoredSkyFixture).Assembly,
        };
        using var scene = DisunityHost.LoadScene(File.ReadAllText(Path.Combine(directory, "authored-sky.plan.json")), options);
        if (RenderSettings.skybox is not { name: "Fixture Sky" })
            throw new InvalidOperationException("SceneLoader did not assign the planned skybox material");

        var cameraObject = DisunityHost.CreateGameObject();
        var camera = cameraObject.AddComponent<Camera>();
        camera.orthographic = true;
        camera.orthographicSize = 1f;
        camera.nearClipPlane = 0.1f;
        camera.farClipPlane = 100f;
        var color = new RenderTexture(4, 4, 0, GraphicsFormat.R8G8B8A8_UNorm);
        var depth = new RenderTexture(4, 4, 32, GraphicsFormat.R8G8B8A8_UNorm);
        var near = new Mesh
        {
            vertices = [new(-1, -1, 0), new(1, -1, 0), new(1, 1, 0), new(-1, 1, 0)],
            uv = [new(0, 0), new(1, 0), new(1, 1), new(0, 1)],
            triangles = [0, 1, 2, 0, 2, 3],
        };
        var material = Resources.Load<Material>("fixture/near")
            ?? throw new InvalidOperationException("nearer fixture material was not loaded");
        var transform = Matrix4x4.TRS(new Vector3(0, 0, -1), Quaternion.identity, new Vector3(0.5f, 0.5f, 1));

        using var commands = new CommandBuffer();
        commands.SetRenderTarget(color, depth);
        commands.ClearRenderTarget(true, true, new Color(0, 0, 0, 1), 1f);
        commands.SetViewProjectionMatrices(camera.worldToCameraMatrix, camera.projectionMatrix);
        commands.DrawMesh(near, transform, material);
        var context = new ScriptableRenderContext();
        context.ExecuteCommandBuffer(commands);
        commands.Clear();
        commands.DrawRendererList(context.CreateSkyboxRendererList(camera));
        context.ExecuteCommandBuffer(commands);
        context.Submit();
        var listPixels = WorldGraphics.RecordReadPixels(color.WorldId, 0, 0, 4, 4);

        commands.Clear();
        commands.SetRenderTarget(color, depth);
        commands.ClearRenderTarget(true, true, new Color(0, 0, 0, 1), 1f);
        commands.SetViewProjectionMatrices(camera.worldToCameraMatrix, camera.projectionMatrix);
        commands.DrawMesh(near, transform, material);
        context.ExecuteCommandBuffer(commands);
        context.DrawSkybox(camera);
        context.Submit();
        var directPixels = WorldGraphics.RecordReadPixels(color.WorldId, 0, 0, 4, 4);
        WorldCompute.Flush();
        Check(TakePixels(listPixels), "renderer list");
        Check(TakePixels(directPixels), "DrawSkybox");
    }

    private static void Check(float[] pixels, string entryPoint)
    {
        if (pixels.Length != 64) throw new InvalidOperationException($"{entryPoint}: expected 16 RGBA texels, got {pixels.Length}");
        foreach (var index in new[] { 0, 3, 12, 15 })
            CheckTexel(pixels, index, [0, 0, 1, 1], entryPoint);
        foreach (var index in new[] { 5, 6, 9, 10 })
            CheckTexel(pixels, index, [1, 0, 0, 1], entryPoint);
    }

    private static void CheckTexel(float[] pixels, int index, float[] expected, string entryPoint)
    {
        for (var channel = 0; channel < 4; channel++)
            if (pixels[index * 4 + channel] != expected[channel])
                throw new InvalidOperationException($"{entryPoint}: texel {index}, channel {channel} was {pixels[index * 4 + channel]}");
    }

    private static float[] TakePixels(ulong request)
    {
        var result = new Visit();
        WorldGraphics.TakePixels(request, &CopyPixels, &result);
        return new ReadOnlySpan<float>(result.Pixels, result.Count).ToArray();
    }

    private struct Visit
    {
        internal fixed float Pixels[64];
        internal int Count;
    }

    [UnmanagedCallersOnly(CallConvs = [typeof(CallConvCdecl)])]
    private static void CopyPixels(void* context, float* rgba, uint count)
    {
        var result = (Visit*)context;
        result->Count = (int)count;
        if (count <= 64)
            new ReadOnlySpan<float>(rgba, (int)count).CopyTo(new Span<float>(result->Pixels, 64));
    }
}
