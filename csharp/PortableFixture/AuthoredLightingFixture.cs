using Disunity.Hosting;
using UnityEngine;
using UnityEngine.Rendering;

namespace PortableFixture;

/// <summary>Keeps the authored MRT producer and lighting combiner in each captured world update.</summary>
public sealed class AuthoredLightingFixture : MonoBehaviour
{
    private const int TargetSize = 8;

    private CommandBuffer _writer = null!;

    public static void Create()
    {
        var fixture = DisunityHost.CreateGameObject().AddComponent<AuthoredLightingFixture>();
        fixture.Initialize();
    }

    private void Initialize()
    {
        var gbuffer = Resources.Load<Material>("fixture/gbuffer")
            ?? throw new InvalidOperationException("fixture/gbuffer material was not loaded");
        var lighting = Resources.Load<Material>("fixture/lighting")
            ?? throw new InvalidOperationException("fixture/lighting material was not loaded");

        var first = new RenderTexture(TargetSize, TargetSize, 0, RenderTextureFormat.ARGB32);
        var second = new RenderTexture(TargetSize, TargetSize, 0, RenderTextureFormat.ARGB32);
        var third = new RenderTexture(TargetSize, TargetSize, 0, RenderTextureFormat.ARGB32);
        gbuffer.SetColor("_Tint", new Color(1f, 0f, 0f, 1f));
        lighting.SetColor("_Tint", new Color(1f, 1f, 1f, 1f));
        lighting.SetTexture("_First", first);
        lighting.SetTexture("_Second", second);

        var mesh = new Mesh
        {
            vertices = [new(-1f, -1f, 0.5f), new(1f, -1f, 0.5f), new(1f, 1f, 0.5f), new(-1f, 1f, 0.5f)],
            uv = [new(0f, 0f), new(1f, 0f), new(1f, 1f), new(0f, 1f)],
            triangles = [0, 1, 2, 0, 2, 3],
        };
        var draw = new MaterialPropertyBlock();
        draw.SetVector("_Place", new Vector4(1f, 1f, 0f, 0f));
        _writer = new CommandBuffer { name = "Authored MRT and lighting" };
        _writer.SetRenderTarget(
            [new RenderTargetIdentifier(first), new RenderTargetIdentifier(second), new RenderTargetIdentifier(third)],
            BuiltinRenderTextureType.None);
        _writer.DrawMesh(mesh, Matrix4x4.identity, gbuffer, 0, -1, draw);
        _writer.SetRenderTarget(BuiltinRenderTextureType.CameraTarget);
        _writer.DrawMesh(mesh, Matrix4x4.identity, lighting, 0, -1, draw);
    }

    private void Update()
    {
        var context = new ScriptableRenderContext();
        context.ExecuteCommandBuffer(_writer);
        context.Submit();
    }
}
