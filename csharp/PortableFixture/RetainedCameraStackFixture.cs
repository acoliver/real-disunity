using Disunity.Hosting;
using UnityEngine;
using UnityEngine.Rendering;

namespace PortableFixture;

/// <summary>Two camera draws with a red-to-blue version boundary, followed by an idle update.</summary>
internal sealed class RetainedCameraStackFixture : MonoBehaviour
{
    private static readonly Color Sentinel = new(1f, 0f, 1f, 1f);
    private readonly RenderTexture _intermediate = new(8, 8, 0, RenderTextureFormat.ARGB32)
    {
        useMipMap = true,
        autoGenerateMips = false,
    };
    private readonly RenderTexture _grab = new(8, 8, 0, RenderTextureFormat.ARGB32);
    private Material _marker = null!;
    private Mesh _mesh = null!;
    private bool _stock;
    private int _updates;

    internal static void Create(bool stock)
    {
        var fixture = DisunityHost.CreateGameObject().AddComponent<RetainedCameraStackFixture>();
        fixture._stock = stock;
        fixture._marker = Resources.Load<Material>("fixture/camera-marker")
            ?? throw new InvalidOperationException("camera marker material was not loaded");
        fixture._mesh = new Mesh
        {
            vertices = [new(-1f, -1f, 0.5f), new(1f, -1f, 0.5f), new(1f, 1f, 0.5f), new(-1f, 1f, 0.5f)],
            uv = [new(0f, 0f), new(1f, 0f), new(1f, 1f), new(0f, 1f)],
            triangles = [0, 1, 2, 0, 2, 3],
        };
        var atlas = Resources.Load<Material>("fixture/camera-overlay")
            ?? throw new InvalidOperationException("camera overlay material was not loaded");
        atlas.SetColor("_Tint", new Color(0, 1, 0, 1));
        atlas.SetVector("_Place", new Vector4(1, 1, 0, 0));
        ScreenUiFixture.AddOverlay().GetComponent<CanvasRenderer>()!.SetMaterial(atlas, null);
    }

    private void Update()
    {
        // The fixture's load step advances scripts once before the viewer owns an encoder.
        ++_updates;
        if (_updates is 1 or 5 || (_stock && _updates > 3)) return;
        using var commands = new CommandBuffer { name = "Retained camera stack" };
        var screen = new RenderTargetIdentifier(BuiltinRenderTextureType.CameraTarget);
        if (_updates is 2 or 3)
        {
            commands.SetRenderTarget(_intermediate);
            commands.ClearRenderTarget(false, true, Sentinel);
            var draw = new MaterialPropertyBlock();
            draw.SetVector("_Place", new Vector4(1f, 1f, 0f, 0f));
            draw.SetColor("_Tint", _updates == 2 ? new Color(1, 0, 0, 1) : new Color(0, 0, 1, 1));
            commands.DrawMesh(_mesh, Matrix4x4.identity, _marker, 0, 0, draw);
        }
        if (!_stock && _updates < 5)
        {
            // A material-free blit copies the intermediate, then the screen samples the grab.
            commands.Blit(new RenderTargetIdentifier(_intermediate), new RenderTargetIdentifier(_grab));
            commands.SetRenderTarget(screen);
            var sample = new MaterialPropertyBlock();
            sample.SetVector("_Place", new Vector4(1f, 1f, 0f, 0f));
            sample.SetColor("_Tint", new Color(1, 1, 1, 1));
            sample.SetTexture("_Albedo", _grab);
            commands.DrawMesh(_mesh, Matrix4x4.identity, _marker, 0, 1, sample);
        }
        if (_updates == 6)
        {
            // The terminal path verifies clear/copy ancestry and supplies a separate raw-screen tap.
            commands.SetRenderTarget(screen);
            commands.ClearRenderTarget(false, true, new Color(1, 1, 0, 1));
        }
        var context = new ScriptableRenderContext();
        context.ExecuteCommandBuffer(commands);
        context.Submit();
    }
}
