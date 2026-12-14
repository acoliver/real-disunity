using Disunity.Hosting;
using UnityEngine;
using UnityEngine.Rendering;

namespace PortableFixture;

/// <summary>Edits the same draw inputs and records one burst of offscreen work per wheel event.</summary>
public sealed class NextTakeFixture : MonoBehaviour
{
    private Camera _camera = null!;
    private Transform _meshTransform = null!;
    private Material _material = null!;
    private RenderTexture _source = null!;
    private RenderTexture _positive = null!;
    private RenderTexture _negative = null!;

    internal static void Create()
    {
        var fixture = DisunityHost.CreateGameObject().AddComponent<NextTakeFixture>();
        RenderSettings.ambientIntensity = 0.5f;
        RenderSettings.defaultReflectionMode = DefaultReflectionMode.Custom;
        RenderSettings.customReflectionTexture = new RenderTexture(8, 8, 0) { dimension = TextureDimension.Cube };
        fixture._source = new RenderTexture(8, 8, 0);
        fixture._positive = new RenderTexture(16, 8, 0);
        fixture._negative = new RenderTexture(32, 8, 0);
        fixture._camera = fixture.gameObject.AddComponent<Camera>();
        fixture._camera.targetTexture = fixture._source;
        var mesh = DisunityHost.CreateGameObject();
        fixture._meshTransform = mesh.transform;
        fixture._material = new Material(DisunityHost.RegisterShader("Fixture/NextTake"));
        mesh.AddComponent<MeshFilter>().sharedMesh = AuthoredFlushFixture.Quad();
        mesh.AddComponent<MeshRenderer>().sharedMaterial = fixture._material;
    }

    private void Update()
    {
        var wheel = Input.mouseScrollDelta;
        if (wheel == Vector2.zero) return;
        if (wheel.x == 4f) RenderSettings.ambientIntensity = wheel.y;
        _meshTransform.position = new Vector3(wheel.x, 0, 4);
        _material.SetFloat("_NextTakeValue", wheel.y);
        _camera.Render();
        Graphics.Blit(_source, wheel.x > 0 ? _positive : _negative);
    }
}
