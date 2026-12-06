using Disunity.Hosting;
using UnityEngine;
using UnityEngine.Rendering;
using Object = UnityEngine.Object;

namespace PortableFixture;

internal sealed class WorldSpriteFixture : MonoBehaviour
{
    private const int Visible = 15, CameraRejected = 20, ListRejected = 21;
    private Camera _base = null!, _overlay = null!;
    private Material _ink = null!, _opaque = null!;
    private Texture _fallback = null!;
    private Mesh _occluder = null!;
    private int _updates;

    internal static void Create()
    {
        var fixture = DisunityHost.CreateGameObject().AddComponent<WorldSpriteFixture>();
        fixture._base = CameraFor(0);
        fixture._overlay = CameraFor((1 << Visible) | (1 << ListRejected));
        fixture.CreateSprites();
        fixture._occluder = new Mesh
        {
            vertices = [new(0.42f, -0.57f, 1), new(0.58f, -0.57f, 1), new(0.58f, -0.43f, 1), new(0.42f, -0.43f, 1)],
            uv = [new(0, 0), new(1, 0), new(1, 1), new(0, 1)],
            colors = [Color.white, Color.white, Color.white, Color.white],
            normals = [Vector3.back, Vector3.back, Vector3.back, Vector3.back],
            triangles = [0, 1, 2, 0, 2, 3],
        };
        ScreenUiFixture.AddOverlay().gameObject.layer = Visible;
    }

    private void CreateSprites()
    {
        var template = Resources.Load<GameObject>("fixture/sprite")!;
        var ink = Object.Instantiate(template).GetComponent<SpriteRenderer>()!;
        _ink = ink.sharedMaterial!;
        _fallback = _ink.mainTexture!;
        // The prefab occupies the lower-left quadrant; the default sprite is its neighbor.
        var parent = DisunityHost.CreateGameObject().transform;
        parent.localScale = new Vector3(1.5f, 1, 1);
        ink.transform.SetParent(parent, false);
        ink.transform.localPosition = new Vector3(-1f / 3, -0.5f, 2);
        var plain = DisunityHost.CreateGameObject();
        plain.layer = Visible;
        plain.transform.SetParent(parent, false);
        plain.transform.localPosition = new Vector3(1f / 3, -0.5f, 2);
        var renderer = plain.AddComponent<SpriteRenderer>();
        renderer.sprite = ink.sprite;
        renderer.color = new Color(0, 1, 0, 0.5f);
        Rejected(template, CameraRejected, -0.5f);
        Rejected(template, ListRejected, 0.5f);

        var white = new Texture2D(1, 1, TextureFormat.RGBA32, false, true);
        white.SetPixel(0, 0, Color.white);
        white.Apply();
        _opaque = new Material(_ink) { renderQueue = 2000, mainTexture = white };
    }

    private static void Rejected(GameObject template, int layer, float x)
    {
        var clone = Object.Instantiate(template);
        clone.layer = layer;
        clone.transform.position = new Vector3(x, 0.72f, 2);
    }

    private static Camera CameraFor(int mask)
    {
        var camera = DisunityHost.CreateGameObject().AddComponent<Camera>();
        camera.orthographic = true;
        camera.orthographicSize = 1;
        camera.aspect = 1;
        camera.nearClipPlane = 0.1f;
        camera.farClipPlane = 10;
        camera.cullingMask = mask;
        return camera;
    }

    private void Update()
    {
        // Draw once after the bridge's load step, then check the shared material after execution.
        if (++_updates == 3 && _ink.mainTexture != _fallback)
            throw new InvalidOperationException("the sprite texture override changed the shared material");
        if (_updates != 2) return;
        var context = new ScriptableRenderContext();
        context.SetupCameraProperties(_base);
        using var commands = new CommandBuffer { name = "World sprite camera stack" };
        commands.SetRenderTarget(new RenderTargetIdentifier(BuiltinRenderTextureType.CameraTarget));
        commands.ClearRenderTarget(RTClearFlags.All, Color.blue, 1, 0);
        commands.DrawMesh(_occluder, Matrix4x4.identity, _opaque, 0, 0);
        context.ExecuteCommandBuffer(commands);
        commands.Clear();

        context.SetupCameraProperties(_overlay);
        if (!_overlay.TryGetCullingParameters(out var parameters))
            throw new InvalidOperationException("overlay culling parameters unavailable");
        var cull = context.Cull(ref parameters);
        var drawing = new DrawingSettings(new ShaderTagId("SpriteInk"), new SortingSettings(_overlay)
            { criteria = SortingCriteria.CommonTransparent });
        drawing.SetShaderPassName(1, new ShaderTagId("SRPDefaultUnlit"));
        var filtering = new FilteringSettings(RenderQueueRange.transparent, (1 << Visible) | (1 << CameraRejected));
        var list = new RendererListParams(cull, drawing, filtering);
        commands.DrawRendererList(context.CreateRendererList(ref list));
        context.ExecuteCommandBuffer(commands);
        context.Submit();
    }
}
