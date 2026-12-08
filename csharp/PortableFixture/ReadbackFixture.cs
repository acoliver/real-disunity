using UnityEngine;
using Disunity.Hosting;
namespace PortableFixture;

/// <summary>Reads two render targets into mipped textures. A checker in the base level disappears only
/// when the 32-pixel image samples a smaller mip; the blue channel identifies the first or second readback.</summary>
public sealed class ReadbackFixture : MonoBehaviour
{
    private const int SecondColorUpdate = 4;
    private static readonly Color First = new(1f, 1f, 0f, 1f);
    private static readonly Color Second = new(0f, 1f, 1f, 1f);

    private Texture2D _source = null!;
    private CanvasRenderer _renderer = null!;
    private int _updates;

    public static void Create()
    {
        var camera = DisunityHost.CreateGameObject().AddComponent<Camera>();
        camera.transform.position = new Vector3(0, 0, -10);
        var canvas = DisunityHost.CreateGameObject();
        var root = canvas.AddComponent<RectTransform>();
        canvas.AddComponent<Canvas>().renderMode = RenderMode.ScreenSpaceOverlay;
        var rect = DisunityHost.CreateGameObject().AddComponent<RectTransform>();
        rect.SetParent(root, false);
        rect.sizeDelta = new Vector2(32, 32);
        var holder = DisunityHost.CreateGameObject();
        var pass = holder.AddComponent<ReadbackFixture>();
        pass._source = new Texture2D(1, 1, TextureFormat.RGBA32, false, true);
        pass._renderer = rect.gameObject.AddComponent<CanvasRenderer>();
        pass._renderer.SetMesh(Quad());
        pass.Read(First, 2048);
    }

    private void Update()
    {
        if (++_updates == SecondColorUpdate) Read(Second, 512);
    }

    private void Read(Color color, int side)
    {
        _source.SetPixel(0, 0, color);
        _source.Apply();
        var drawn = new RenderTexture(side, side, 0);
        Graphics.Blit(_source, drawn);
        var previous = RenderTexture.active;
        var target = new Texture2D(side, side, TextureFormat.RGBA32, true) { filterMode = FilterMode.Point };
        try
        {
            RenderTexture.active = drawn;
            target.ReadPixels(new Rect(0, 0, side, side), 0, 0);
        }
        finally { RenderTexture.active = previous; }
        UnityEngine.Object.Destroy(drawn);
        var colors = target.GetPixels();
        for (var y = 0; y < side; y++)
            for (var x = 0; x < side; x++)
                colors[y * side + x].r = (x ^ y) & 1;
        target.SetPixels(colors);
        target.Apply(true);
        target.Apply(true);
        _renderer.SetTexture(target);
    }

    private static Mesh Quad() => new()
    {
        vertices = [new(-16, -16, 0), new(16, -16, 0), new(16, 16, 0), new(-16, 16, 0)],
        uv = [new(0, 1), new(1, 1), new(1, 0), new(0, 0)],
        triangles = [0, 1, 2, 0, 2, 3],
    };
}
