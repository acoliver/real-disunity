using Disunity.Hosting;
using UnityEngine;
using UnityEngine.Rendering;

namespace PortableFixture;

internal sealed class WorldCanvasFixture : MonoBehaviour
{
    private const int WorldLayer = 15, ExcludedLayer = 20;
    private Camera _base = null!, _overlay = null!;
    private Material _occluderMaterial = null!, _labelMaterial = null!;
    private Texture2D _fallback = null!;
    private Material _instance = null!;
    private CanvasRenderer _label = null!;
    private Mesh _occluder = null!;
    private int _updates;

    internal static void Create()
    {
        var fixture = DisunityHost.CreateGameObject().AddComponent<WorldCanvasFixture>();
        fixture._base = CameraFor(0);
        fixture._overlay = CameraFor(1 << WorldLayer);
        fixture._occluderMaterial = Load("occluder");
        fixture._occluderMaterial.SetVector("_ClipRect", new Vector4(-1, -1, 1, 1));
        fixture._occluderMaterial.mainTexture = Image(new Color32(255, 255, 255, 255));
        fixture._occluder = Quad(-0.16f, -0.68f, 0.14f, -0.37f, 1);
        fixture._occluder.colors = [Color.white, Color.white, Color.white, Color.white];
        fixture.CreateWorldGraphics();
        ScreenUiFixture.AddOverlay().gameObject.layer = WorldLayer;
    }

    private void CreateWorldGraphics()
    {
        var root = DisunityHost.CreateGameObject();
        var rect = root.AddComponent<RectTransform>();
        root.AddComponent<Canvas>().renderMode = RenderMode.WorldSpace;
        _labelMaterial = Load("label");
        _fallback = Image(new Color32(255, 0, 255, 255));
        _labelMaterial.mainTexture = _fallback;
        _labelMaterial.SetVector("_ClipRect", new Vector4(-1, -1, 1, 1));
        var explicitImage = Image(new Color32(255, 255, 0, 255));
        var triangle = Triangle(new(-0.875f, -0.75f, 2), new(0.875f, -0.75f, 2), new(-0.875f, 0.5f, 2));
        triangle.colors = [new(1, 0, 1, 1), new(1, 0, 1, 1), new(1, 0, 1, 1)];
        _instance = new Material(_labelMaterial);
        _label = Graphic(rect, WorldLayer, triangle, _instance, explicitImage);
        _label.EnableRectClipping(new Rect(-0.875f, -0.75f, 1.5f, 0.75f));
        Graphic(rect, ExcludedLayer,
            Triangle(new(0.25f, 0.125f, 2), new(0.875f, 0.125f, 2), new(0.25f, 0.875f, 2)),
            _labelMaterial, explicitImage);

        var writer = Load("writer");
        writer.SetInt("_ColorMask", 0);
        writer.SetVector("_ClipRect", new Vector4(-1, -1, 1, 1));
        Color32 transparent = new(255, 255, 255, 0);
        writer.mainTexture = Image(transparent);
        // Keep the two stencil probes away from the midpoint where the alpha texels meet.
        Graphic(rect, WorldLayer, Quad(-0.97f, -0.62f, 0, -0.2f, 2), writer,
            Image(new Color32(255, 255, 255, 255), transparent));
    }

    private static Camera CameraFor(int mask)
    {
        var camera = DisunityHost.CreateGameObject().AddComponent<Camera>();
        camera.orthographic = true;
        camera.orthographicSize = 1;
        camera.nearClipPlane = 0.1f;
        camera.farClipPlane = 10;
        camera.cullingMask = mask;
        return camera;
    }

    private static Material Load(string name) => Resources.Load<Material>($"fixture/{name}")
        ?? throw new InvalidOperationException($"world canvas material {name} was not loaded");

    private static CanvasRenderer Graphic(RectTransform root, int layer, Mesh mesh, Material material, Texture texture)
    {
        var leaf = DisunityHost.CreateGameObject();
        leaf.layer = layer;
        leaf.AddComponent<RectTransform>().SetParent(root, false);
        var renderer = leaf.AddComponent<CanvasRenderer>();
        renderer.SetMesh(mesh);
        renderer.SetMaterial(material, null);
        renderer.SetTexture(texture);
        return renderer;
    }

    private static Texture2D Image(params Color32[] texels)
    {
        var image = new Texture2D(texels.Length, 1, TextureFormat.RGBA32, false, true)
        {
            filterMode = FilterMode.Point,
            wrapMode = TextureWrapMode.Clamp,
        };
        image.SetPixels32(texels);
        image.Apply();
        return image;
    }

    private static Texture2D AlphaMask()
    {
        var image = new Texture2D(2, 1, TextureFormat.Alpha8, false, true) { filterMode = FilterMode.Point };
        image.LoadRawTextureData(new byte[] { 255, 0 });
        image.Apply();
        return image;
    }

    private static Mesh Triangle(Vector3 a, Vector3 b, Vector3 c) => new()
    {
        vertices = [a, b, c], normals = [Vector3.back, Vector3.back, Vector3.back], uv = [new(0, 0), new(1, 0), new(0, 1)], triangles = [0, 1, 2],
    };

    private static Mesh Quad(float left, float bottom, float right, float top, float depth) => new()
    {
        vertices = [new(left, bottom, depth), new(right, bottom, depth), new(right, top, depth), new(left, top, depth)],
        uv = [new(0, 0), new(1, 0), new(1, 1), new(0, 1)], triangles = [0, 1, 2, 0, 2, 3],
    };

    private void Update()
    {
        // The bridge's load step has no viewer encoder. Then draw plain, stencil-tested, and fallback frames.
        if (++_updates is < 2 or > 4) return;
        if (_updates == 4)
        {
            _instance.SetTexture(Shader.PropertyToID("_MainTex"), AlphaMask());
            if (_labelMaterial.mainTexture != _fallback)
                throw new InvalidOperationException("editing the instance changed the shared material texture");
            _label.SetTexture(null);
        }
        var context = new ScriptableRenderContext();
        context.SetupCameraProperties(_base);
        using var commands = new CommandBuffer { name = "World canvas camera stack" };
        commands.SetRenderTarget(new RenderTargetIdentifier(BuiltinRenderTextureType.CameraTarget));
        commands.ClearRenderTarget(RTClearFlags.All, Color.blue, 1, 0);
        commands.DrawMesh(_occluder, Matrix4x4.identity, _occluderMaterial, 0, 0);
        context.ExecuteCommandBuffer(commands);
        commands.Clear();

        context.SetupCameraProperties(_overlay);
        if (!_overlay.TryGetCullingParameters(out var parameters))
            throw new InvalidOperationException("overlay culling parameters unavailable");
        var cull = context.Cull(ref parameters);
        if (_updates == 3) commands.DrawRendererList(List(context, cull, "CanvasWriter"));
        commands.DrawRendererList(List(context, cull, _updates == 3 ? "CanvasTest" : "CanvasLabel"));
        context.ExecuteCommandBuffer(commands);
        context.Submit();
    }

    private RendererList List(ScriptableRenderContext context, CullingResults cull, string pass)
    {
        var sorting = new SortingSettings(_overlay) { criteria = SortingCriteria.CommonTransparent };
        var drawing = new DrawingSettings(new ShaderTagId(pass), sorting);
        // Let the camera mask exclude the second triangle; the list itself accepts both layers.
        var filtering = new FilteringSettings(RenderQueueRange.transparent, (1 << WorldLayer) | (1 << ExcludedLayer));
        var parameters = new RendererListParams(cull, drawing, filtering);
        return context.CreateRendererList(ref parameters);
    }
}
