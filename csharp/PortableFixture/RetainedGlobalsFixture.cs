using Disunity.Hosting;
using UnityEngine;

namespace PortableFixture;

/// <summary>Records a blit and triggers a synchronous readback without executing any graphics.</summary>
public sealed class RetainedGlobalsFixture : MonoBehaviour
{
    private RenderTexture _source = null!;
    private RenderTexture _target = null!;

    internal static void Create()
    {
        var fixture = DisunityHost.CreateGameObject().AddComponent<RetainedGlobalsFixture>();
        fixture._source = new RenderTexture(8, 8, 0);
        fixture._target = new RenderTexture(16, 8, 0);
        Shader.SetGlobalFloat("_RetainedEdited", 0.25f);
        Shader.SetGlobalFloat("_RetainedUntouched", 4f);
    }

    private void Update()
    {
        var wheel = Input.mouseScrollDelta;
        if (wheel == Vector2.zero) return;
        Graphics.Blit(_source, _target);
        if (wheel.x < 0) Shader.SetGlobalFloat("_RetainedEdited", 0.75f);
        using var buffer = new ComputeBuffer(1, 4);
        buffer.GetData(new byte[4]);
    }
}
