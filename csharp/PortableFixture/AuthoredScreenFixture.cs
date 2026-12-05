using Disunity.Hosting;
using UnityEngine;
using UnityEngine.Experimental.Rendering;
using UnityEngine.Rendering;

namespace PortableFixture;

public sealed class AuthoredScreenFixture : MonoBehaviour
{
    private int _updates;
    internal bool Headless { get; set; }

    private void Update()
    {
        ++_updates;
        if (Headless)
        {
            if (_updates == 2)
            {
                Draw(Color.blue);
                var texture = new RenderTexture(4, 4, 0, GraphicsFormat.R8G8B8A8_UNorm);
                WorldGraphics.RecordReadPixels(texture.WorldId, 0, 0, 4, 4);
                var compute = DisunityHost.RegisterComputeShader("Fixture/SnapshotOnly", "unused.assets", 1, [("Copy", [1u, 1u, 1u])]);
                compute.Dispatch(0, 1, 1, 1);
            }
            return;
        }
        if (_updates == 2) Draw(Color.red);
        if (_updates == 4) Draw(Color.blue);
        if (_updates is 2 or 4) WorldCompute.Flush();
    }

    internal static void Draw(Color marker)
    {
        using var commands = new CommandBuffer();
        commands.SetRenderTarget(BuiltinRenderTextureType.CameraTarget);
        commands.ClearRenderTarget(false, true, new Color(1, 0, 1, 1));
        commands.SetGlobalVector("_Tint", new Vector4(marker.r, marker.g, marker.b, marker.a));
        AuthoredFlushFixture.Draw(commands, AuthoredFlushFixture.Quad(), Resources.Load<Material>("fixture/camera-marker")!, 1, 0);
        AuthoredFlushFixture.Execute(commands);
    }
}
