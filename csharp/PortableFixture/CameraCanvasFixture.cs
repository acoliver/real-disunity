using Disunity.Hosting;
using UnityEngine;
using UnityEngine.Rendering;

namespace PortableFixture;

internal sealed class CameraCanvasFixture : MonoBehaviour
{
    private const string Grab = "_CanvasGrab";
    private static readonly Color Sentinel = new(1, 0, 1, 1);
    private static readonly RenderTargetIdentifier Screen = new(BuiltinRenderTextureType.CameraTarget);
    private readonly Camera[] _cameras = new Camera[2];
    private readonly RenderTexture[] _targets = [new(8, 8, 0), new(12, 12, 0)];
    private readonly RenderTexture[] _grabs = [new(8, 8, 0), new(12, 12, 0)];
    private Texture2D _black = null!;
    private Material _sample = null!;
    private readonly Material[] _paint = new Material[2];
    private Mesh _quad = null!;
    private int _updates;
    internal enum Mode { Whole, Flush, Missing }
    private Mode _mode;

    internal static void Create(Mode mode)
    {
        var fixture = DisunityHost.CreateGameObject().AddComponent<CameraCanvasFixture>();
        fixture._mode = mode;
        fixture._sample = Resources.Load<Material>("fixture/canvas-sample")!;
        fixture._sample.SetColor("_Tint", Color.white);
        fixture._sample.SetVector("_Place", new Vector4(1, 1, 0, 0));
        var markerMaterial = Resources.Load<Material>("fixture/canvas-paint")!;
        fixture._quad = Quad(-1, -1, 2);
        for (int i = 0; i < 2; i++)
        {
            var camera = DisunityHost.CreateGameObject().AddComponent<Camera>();
            camera.transform.position = new Vector3(0, 0, -10);
            camera.cullingMask = 1 << (8 + i);
            fixture._cameras[i] = camera;
            var marker = DisunityHost.CreateGameObject();
            marker.layer = 8 + i;
            marker.AddComponent<MeshFilter>().sharedMesh = fixture._quad;
            var paint = new Material(markerMaterial);
            fixture._paint[i] = paint;
            paint.SetColor("_Tint", i == 0 ? Color.red : Color.green);
            paint.SetVector("_Place", new Vector4(1, 1, 0, 0));
            marker.AddComponent<MeshRenderer>().sharedMaterial = paint;
            fixture.AddCanvas(camera, -29 + i * 16, i);
        }
        fixture.AddCanvas(null, 3, 2);
        fixture._black = new Texture2D(1, 1, TextureFormat.RGBA32, false, true);
        fixture._black.SetPixel(0, 0, Color.black);
        fixture._black.Apply(false, true);
        Shader.SetGlobalTexture(Grab, fixture._black);
    }

    private void AddCanvas(Camera? camera, int x, int order)
    {
        var root = DisunityHost.CreateGameObject();
        var rect = root.AddComponent<RectTransform>();
        var canvas = root.AddComponent<Canvas>();
        canvas.renderMode = camera == null ? RenderMode.ScreenSpaceOverlay : RenderMode.ScreenSpaceCamera;
        canvas.worldCamera = camera;
        canvas.sortingOrder = order;
        var child = DisunityHost.CreateGameObject();
        child.AddComponent<RectTransform>().SetParent(rect, false);
        var renderer = child.AddComponent<CanvasRenderer>();
        renderer.SetMesh(Quad(x, -12, 28, 40));
        renderer.SetMaterial(_sample, null);
    }

    private static Mesh Quad(float x, float y, float width, float? height = null) => new()
    {
        vertices = [new(x, y, 0), new(x + width, y, 0), new(x + width, y + (height ?? width), 0), new(x, y + (height ?? width), 0)],
        uv = [new(0, 1), new(1, 1), new(1, 0), new(0, 0)],
        triangles = [0, 1, 2, 0, 2, 3],
    };

    private void Update()
    {
        if (++_updates == 1) return;
        var context = new ScriptableRenderContext();
        using var commands = new CommandBuffer();
        commands.SetRenderTarget(Screen);
        commands.ClearRenderTarget(false, true, Sentinel);
        context.ExecuteCommandBuffer(commands);
        if (_updates >= 3)
        {
            // Repeat A's cull without consuming a UI list, and replace B's grab contents.
            Cull(context, _cameras[0]);
            _paint[1].SetColor("_Tint", Color.blue);
        }
        for (int i = 0; i < _cameras.Length; i++) DrawCamera(context, i);
        context.Submit();
    }

    private static CullingResults Cull(ScriptableRenderContext context, Camera camera)
    {
        if (!camera.TryGetCullingParameters(out var culling)) throw new InvalidOperationException("fixture camera has no cull");
        return context.Cull(ref culling);
    }

    private void DrawCamera(ScriptableRenderContext context, int i)
    {
        var camera = _cameras[i];
        var culled = Cull(context, camera);
        bool resetBeforeUi = i == 0 && _updates >= 3;
        var drawing = new DrawingSettings(new ShaderTagId(resetBeforeUi ? "Empty" : "Alpha"), new SortingSettings(camera)
            { criteria = SortingCriteria.CommonTransparent });
        var parameters = new RendererListParams(culled, drawing, new FilteringSettings(RenderQueueRange.transparent));
        var transparent = context.CreateRendererList(ref parameters);
        var ui = context.CreateUIOverlayRendererList(camera);
        using var commands = new CommandBuffer();
        commands.SetRenderTarget(_targets[i]);
        commands.ClearRenderTarget(false, true, Sentinel);
        commands.DrawRendererList(transparent);
        if (!resetBeforeUi)
        {
            commands.Blit(_targets[i], _grabs[i]);
            commands.SetGlobalTexture(Grab, _grabs[i]);
        }
        else
        {
            // There is no intervening raster work: the event itself must observe black.
            commands.SetGlobalTexture(Grab, _black);
        }
        commands.SetRenderTarget(Screen);
        if (!resetBeforeUi)
        {
            commands.EnableScissorRect(new Rect(4 + 16 * i, 0, 8, 4));
            commands.DrawMesh(_quad, Matrix4x4.identity, _sample, 0, 0);
        }
        commands.EnableScissorRect(new Rect(4 + 16 * i, 4, 8, 8));
        // The second frame still culls and draws A's transparent list but never consumes its UI list.
        if (!(_mode == Mode.Missing && resetBeforeUi)) commands.DrawRendererList(ui);
        if (_mode != Mode.Whole && i == 0)
        {
            context.ExecuteCommandBuffer(commands);
            context.Submit();
            WorldCompute.Flush();
            commands.Clear();
            commands.SetRenderTarget(Screen);
            commands.EnableScissorRect(new Rect(4, 4, 8, 8));
        }
        commands.SetGlobalTexture(Grab, _black);
        commands.DrawMesh(_quad, Matrix4x4.identity, _sample, 0, 0);
        commands.DisableScissorRect();
        context.ExecuteCommandBuffer(commands);
    }
}
