using Disunity.Hosting;
using UnityEngine;

namespace PortableFixture;

public sealed class RetainedUiFixture : MonoBehaviour
{
    private Action<float> _edit = null!;

    private void Update()
    {
        var wheel = Input.mouseScrollDelta.x;
        if (wheel != 0) _edit(wheel);
    }

    internal static void Create()
    {
        var camera = DisunityHost.CreateGameObject().AddComponent<Camera>();
        camera.transform.position = new Vector3(0, 0, -10);
        camera.orthographic = false;
        camera.fieldOfView = 90;
        var (mesh, material, renderer) = Background();
        var canvas = DisunityHost.CreateGameObject();
        var root = canvas.AddComponent<RectTransform>();
        var screen = canvas.AddComponent<Canvas>();
        screen.renderMode = RenderMode.ScreenSpaceOverlay;
        screen.sortingOrder = 7;
        // Allocate the front child first: hierarchy, not identity, must determine overlap.
        var front = Rectangle(null, 32);
        var back = Rectangle(root, 48);
        Graphic(back, new Color(0, 0, 1, 1), out var image);
        var label = Rectangle(back, 32);
        var text = DisunityHost.CreateText(label.gameObject,
            DisunityHost.RegisterFont(SyntheticFont.Bytes()));
        text.text = "A";
        text.fontSize = 32;
        text.color = new Color(1, 1, 1, 1);
        front.SetParent(label, false);
        var graphic = Graphic(front, new Color(0, 1, 0, 1));
        graphic.EnableRectClipping(new Rect(-8, -8, 8, 8));
        var behind = Rectangle(null, 64);
        var underlay = behind.gameObject.AddComponent<Canvas>();
        underlay.renderMode = RenderMode.ScreenSpaceOverlay;
        underlay.sortingOrder = -3;
        Graphic(Rectangle(behind, 56), new Color(1, 1, 0, 1));
        var spatial = Rectangle(null, 8);
        spatial.gameObject.AddComponent<Canvas>().renderMode = RenderMode.WorldSpace;
        Graphic(Rectangle(spatial, 8), new Color(1, 0, 1, 1));
        UnavailableGraphics(root);

        // Drive same-ID asset edits independently of the renderer slot.
        canvas.AddComponent<RetainedUiFixture>()._edit = wheel =>
        {
            if (wheel == 1) text.text = "";
            if (wheel == 4) text.text = "A";
            if (wheel == 13) camera.orthographic = true;
            if (wheel == 14) camera.orthographic = false;
            if (wheel == 2 || wheel == 13)
            {
                text.text = "A";
                var vertices = mesh.vertices;
                vertices[0].x = -18;
                mesh.vertices = vertices;
                image.SetPixel(0, 0, Color.white);
                image.Apply();
            }
            if (wheel == 3)
            {
                text.text = "";
                material.mainTexture = image;
            }
            // Keep the renderer enabled and the same mesh bound across both stores.
            if (wheel == 5) mesh.subMeshCount = 0;
            if (wheel == 7)
            {
                // Finite and nonempty, but outside the scene's millimetre range.
                var vertices = mesh.vertices;
                vertices[0].x = 1e30f;
                mesh.vertices = vertices;
            }
            if (wheel == 8)
            {
                image.SetPixel(0, 0, Color.white);
                image.Apply();
            }
            if (wheel == 6)
            {
                // Vertex 1 has no adjacent face to supply a normal after the edit.
                mesh.normals = [Vector3.back, Vector3.back, Vector3.back, Vector3.back];
                mesh.triangles = [0, 3, 2];
            }
            if (wheel == 9)
            {
                renderer.enabled = false;
                camera.transform.position = new Vector3(4, 3, -12);
                camera.fieldOfView = 55;
                camera.nearClipPlane = 0.5f;
                camera.farClipPlane = 120;
            }
            if (wheel == 10) renderer.enabled = true;
            if (wheel == 15)
            {
                renderer.enabled = true;
                text.text = "";
            }
        };
    }

    private static void UnavailableGraphics(Transform root)
    {
        Texture[] unavailable = [new RenderTexture(1, 1, 0),
            new Texture2D(1, 1, TextureFormat.Alpha8, false),
            new Texture2D(1, 1, TextureFormat.RGBAHalf, false)];
        foreach (var texture in unavailable)
        {
            var graphic = Graphic(Rectangle(root, 64), new Color(1, 0, 1, 1));
            graphic.SetTexture(texture);
        }
    }

    private static (Mesh, Material, MeshRenderer) Background()
    {
        var shown = DisunityHost.CreateGameObject();
        var mesh = new Mesh
        {
            vertices = [new(-20, -20, 0), new(20, -20, 0), new(20, 20, 0), new(-20, 20, 0)],
            triangles = [0, 2, 1, 0, 3, 2],
        };
        shown.AddComponent<MeshFilter>().sharedMesh = mesh;
        var material = new Material(DisunityHost.RegisterShader("Fixture/Plain"));
        material.SetColor("_Color", new Color(1, 0, 0, 1));
        var renderer = shown.AddComponent<MeshRenderer>();
        renderer.sharedMaterial = material;
        return (mesh, material, renderer);
    }

    private static RectTransform Rectangle(Transform? parent, float size)
    {
        var rect = DisunityHost.CreateGameObject().AddComponent<RectTransform>();
        rect.sizeDelta = new Vector2(size, size);
        if (parent != null) rect.SetParent(parent, false);
        return rect;
    }

    private static CanvasRenderer Graphic(RectTransform rect, Color color) => Graphic(rect, color, out _);

    private static CanvasRenderer Graphic(RectTransform rect, Color color, out Texture2D texture)
    {
        var half = rect.sizeDelta.x / 2;
        var mesh = new Mesh
        {
            vertices = [new(-half, -half, 0), new(half, -half, 0),
                new(half, half, 0), new(-half, half, 0)],
            uv = [new(0, 1), new(1, 1), new(1, 0), new(0, 0)],
            triangles = [0, 1, 2, 0, 2, 3],
        };
        texture = new Texture2D(1, 1, TextureFormat.RGBA32, false, true);
        texture.SetPixel(0, 0, color);
        texture.Apply();
        var renderer = rect.gameObject.AddComponent<CanvasRenderer>();
        renderer.SetMesh(mesh);
        renderer.SetTexture(texture);
        return renderer;
    }
}
