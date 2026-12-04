using UnityEngine;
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
            if (_updates == 2) Draw(Color.blue);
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
