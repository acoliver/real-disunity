using Disunity.Hosting;
using UnityEngine;

namespace PortableFixture;

/// <summary>An ordinary canvas quad and after it a hidden mask on the engine's own UI/Default material: colour mask 0,
/// writing stencil.</summary>
internal static class UiHiddenMaskFixture
{
    internal static void Create()
    {
        var root = DisunityHost.CreateGameObject();
        var canvas = root.AddComponent<RectTransform>();
        root.AddComponent<Canvas>().renderMode = RenderMode.ScreenSpaceOverlay;
        Quad(canvas);
        var mask = new Material(Canvas.GetDefaultCanvasMaterial());
        mask.SetInt("_ColorMask", 0);
        mask.SetInt("_StencilOp", 2);
        mask.SetInt("_StencilWriteMask", 1);
        var hidden = Quad(canvas);
        hidden.materialCount = 1;
        hidden.SetMaterial(mask, 0);
        var camera = DisunityHost.CreateGameObject().AddComponent<Camera>();
        camera.transform.position = new Vector3(0, 0, -10);
    }

    private static CanvasRenderer Quad(RectTransform canvas)
    {
        var rect = DisunityHost.CreateGameObject().AddComponent<RectTransform>();
        rect.SetParent(canvas, false);
        rect.sizeDelta = new Vector2(32, 32);
        var mesh = new Mesh
        {
            vertices = [new(-16, -16, 0), new(-16, 16, 0), new(16, 16, 0), new(16, -16, 0)],
            uv = [new(0, 0), new(0, 1), new(1, 1), new(1, 0)],
            triangles = [0, 1, 2, 2, 3, 0],
        };
        var renderer = rect.gameObject.AddComponent<CanvasRenderer>();
        renderer.SetMesh(mesh);
        var texture = new Texture2D(1, 1, TextureFormat.RGBA32, false, true);
        texture.SetPixel(0, 0, Color.white);
        texture.Apply();
        renderer.SetTexture(texture);
        return renderer;
    }
}
