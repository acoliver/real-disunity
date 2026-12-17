using UnityEngine;
using UnityEngine.Rendering;

namespace PortableFixture;

public sealed class SetupTargetsFixture : MonoBehaviour
{
    private void Start()
    {
        var first = new RenderTexture(8, 8, 24);
        var second = new RenderTexture(8, 8, 0);
        var depth = new RenderTexture(8, 8, 24);
        var fresh = new RenderTexture(8, 8, 0);

        Graphics.SetRenderTarget([first.colorBuffer, second.colorBuffer], depth.depthBuffer);
        var setup = new RenderTargetSetup([second.colorBuffer, first.colorBuffer], depth.depthBuffer);
        Graphics.SetRenderTarget(setup);
        CheckActive(second, depth, fresh);

        var replacement = new RenderTargetSetup([fresh.colorBuffer, first.colorBuffer], first.depthBuffer);
        replacement.colorLoad[1] = RenderBufferLoadAction.Clear;
        ExpectUnsupported(replacement, "color buffer 1", second, depth, fresh);
        replacement.colorLoad[1] = RenderBufferLoadAction.Load;
        replacement.depthStore = RenderBufferStoreAction.DontCare;
        ExpectUnsupported(replacement, "the depth buffer", second, depth, fresh);

        // A new binding here would hide any partial change made by a rejected setup.
        using var commands = new CommandBuffer();
        commands.ClearRenderTarget(true, true, new Color(0.25f, 0.5f, 0.75f, 1f));
        Graphics.ExecuteCommandBuffer(commands);
    }

    private static void ExpectUnsupported(RenderTargetSetup setup, string surface,
        RenderTexture color, RenderTexture depth, RenderTexture fresh)
    {
        try
        {
            Graphics.SetRenderTarget(setup);
            throw new InvalidOperationException($"unsupported actions accepted for {surface}");
        }
        catch (NotSupportedException error) when (error.GetType() == typeof(NotSupportedException)
            && error.Message == $"Graphics.SetRenderTarget: {surface} supports only Load and Store actions")
        {
            CheckActive(color, depth, fresh);
        }
    }

    private static void CheckActive(RenderTexture color, RenderTexture depth, RenderTexture fresh)
    {
        if (!Graphics.activeColorBuffer.Equals(color.colorBuffer)
            || !Graphics.activeDepthBuffer.Equals(depth.depthBuffer)
            || !ReferenceEquals(RenderTexture.active, color) || fresh.IsCreated())
            throw new InvalidOperationException("unexpected active buffers, active texture or fresh texture creation");
    }
}
