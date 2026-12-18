using Disunity.Hosting;
using UnityEngine;
using UnityEngine.Rendering;

namespace PortableFixture;

/// <summary>A mesh with a textured material that the stock scene draws, and a script that clears the screen to yellow with a command
/// buffer only from its fourth Update on, so a window sends the stock scene for the first updates and then has the game's own
/// screen to show in its place.</summary>
public sealed class ScreenMeshFixture : MonoBehaviour
{
    private const int FirstDrawingUpdate = 4;
    private static readonly Color Cleared = new(1f, 1f, 0f, 1f);

    private CommandBuffer _buffer = null!;
    private int _updates;

    public static void Create()
    {
        var camera = DisunityHost.CreateGameObject().AddComponent<Camera>();
        camera.transform.position = new Vector3(0, 0, -10);
        camera.orthographic = false;
        camera.fieldOfView = 90;
        camera.nearClipPlane = 0.5f;
        camera.farClipPlane = 200;

        var mesh = new Mesh
        {
            vertices = [new(-20, -20, 0), new(20, -20, 0), new(20, 20, 0), new(-20, 20, 0)],
            triangles = [0, 2, 1, 0, 3, 2],
        };
        var image = new Texture2D(4, 4, TextureFormat.RGBA32, false, true);
        image.SetPixel(0, 0, Color.white);
        image.Apply();
        var material = new Material(DisunityHost.RegisterShader("Fixture/Plain"));
        material.mainTexture = image;
        var shown = DisunityHost.CreateGameObject();
        shown.AddComponent<MeshFilter>().sharedMesh = mesh;
        shown.AddComponent<MeshRenderer>().sharedMaterial = material;

        var pass = DisunityHost.CreateGameObject().AddComponent<ScreenMeshFixture>();
        pass._buffer = new CommandBuffer();
        pass._buffer.SetRenderTarget(BuiltinRenderTextureType.CameraTarget);
        pass._buffer.ClearRenderTarget(true, true, Cleared);
    }

    private void Update()
    {
        _updates++;
        if (_updates >= FirstDrawingUpdate) Graphics.ExecuteCommandBuffer(_buffer);
    }
}
