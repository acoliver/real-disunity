using Disunity.Hosting;
using UnityEngine;
using UnityEngine.Rendering;

namespace PortableFixture;

/// <summary>Draws the marker into a texture, dispatches the kernel that reads it, and shows both textures side by side on
/// the screen: the marker on the left and the kernel's output on the right. The output starts blue and the kernel turns it
/// green. With a flush, one Update of the open window records, flushes, checks and shows the work. Without one, either one
/// Update records and shows it or an Update records it and a later Update shows it.</summary>
public sealed class WindowedComputeFixture : MonoBehaviour
{
    // The load step runs the first Update, so the second is the first frame the window advances.
    private const int FirstFrame = 2;
    private const int LaterFrame = 4;

    internal enum Mode { Flush, SameUpdate, LaterUpdate }

    private RenderTexture _input = null!;
    private RenderTexture _output = null!;
    private ComputeBuffer _buffer = null!;
    private Mesh _mesh = null!;
    private Material _material = null!;
    private Mode _mode;
    private int _updates;

    internal static void Create(Mode mode)
    {
        var fixture = DisunityHost.CreateGameObject().AddComponent<WindowedComputeFixture>();
        fixture._input = AuthoredFlushFixture.Target();
        fixture._output = AuthoredFlushFixture.Target(storage: true);
        fixture._buffer = new ComputeBuffer(16, 4);
        fixture._mesh = AuthoredFlushFixture.Quad();
        fixture._material = Resources.Load<Material>("fixture/camera-marker")!;
        fixture._mode = mode;
    }

    private void Update()
    {
        ++_updates;
        if (_updates == FirstFrame) Compute();
        // The host only logs what an Update throws, so a failed check has to keep Show from drawing.
        if (_mode == Mode.Flush && _updates == FirstFrame) FlushAndCheck();
        if (_updates == (_mode == Mode.LaterUpdate ? LaterFrame : FirstFrame)) Show();
    }

    private void FlushAndCheck()
    {
        var pixels = WorldGraphics.RecordReadPixels(_output.WorldId, 0, 0, 4, 4);
        WorldCompute.Flush();
        AuthoredFlushFixture.CheckPixels(pixels, [0, 1, 0, 1]);
        AuthoredFlushFixture.CheckWords(_buffer);
    }

    private void Compute()
    {
        using var commands = new CommandBuffer();
        AuthoredFlushFixture.DrawMarker(commands, _input, _mesh, _material);
        commands.SetRenderTarget(_output);
        commands.ClearRenderTarget(false, true, Color.blue);
        AuthoredFlushFixture.Execute(commands);
        AuthoredFlushFixture.Dispatch(_input, _output, _buffer);
    }

    private void Show()
    {
        using var commands = new CommandBuffer();
        commands.SetRenderTarget(BuiltinRenderTextureType.CameraTarget);
        commands.ClearRenderTarget(false, true, new Color(1, 1, 0, 1));
        commands.SetGlobalVector("_Tint", Vector4.one);
        Sample(commands, _input, -0.5f);
        Sample(commands, _output, 0.5f);
        AuthoredFlushFixture.Execute(commands);
    }

    /// <summary>Draws <paramref name="texture"/> over one half of the screen with the material's second pass.</summary>
    private void Sample(CommandBuffer commands, RenderTexture texture, float offset)
    {
        var block = new MaterialPropertyBlock();
        block.SetVector("_Place", new Vector4(0.5f, 1, offset, 0));
        block.SetTexture("_Albedo", texture);
        commands.DrawMesh(_mesh, Matrix4x4.identity, _material, 0, 1, block);
    }
}
