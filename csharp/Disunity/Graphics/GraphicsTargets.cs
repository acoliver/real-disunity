using Disunity.Hosting;
using Disunity.Native;
using UnityEngine.Rendering;

namespace UnityEngine;

/// <summary>
/// The render target calls that take a <see cref="RenderTexture"/>. As the engine's choice they only change
/// <see cref="RenderTexture.active"/>, since nothing is drawn into the texture: a texture becomes the active one (and is
/// created if it was not), and null makes the screen the target again. A mip level or depth slice the texture does not
/// have is an <see cref="ArgumentException"/>. Each argument count is its own overload, because a compiled game calls the
/// overload it was built against. Direct <see cref="RenderBuffer"/> overloads and setup bindings validate the complete ordered color set and optional
/// depth surface, then record one world target command and expose the first color and explicit depth as the active buffers.
/// An all-zero depth token records no separate depth target.
/// </summary>
public static partial class Graphics
{
    public static void SetRenderTarget(RenderTexture rt) => SetRenderTarget(rt, 0, CubemapFace.Unknown, 0);

    public static void SetRenderTarget(RenderTexture rt, int mipLevel) => SetRenderTarget(rt, mipLevel, CubemapFace.Unknown, 0);

    public static void SetRenderTarget(RenderTexture rt, int mipLevel, CubemapFace face) => SetRenderTarget(rt, mipLevel, face, 0);

    public static void SetRenderTarget(RenderBuffer colorBuffer, RenderBuffer depthBuffer) => SetRenderTarget([colorBuffer], depthBuffer, 0, CubemapFace.Unknown, 0);

    /// <summary>Validates the complete setup before binding its ordered color buffers and optional depth buffer.</summary>
    public static void SetRenderTarget(RenderTargetSetup setup)
    {
        ArgumentNullException.ThrowIfNull(setup.color);
        ArgumentNullException.ThrowIfNull(setup.colorLoad);
        ArgumentNullException.ThrowIfNull(setup.colorStore);
        if (setup.colorLoad.Length != setup.color.Length || setup.colorStore.Length != setup.color.Length)
            throw new ArgumentException("Graphics.SetRenderTarget: color load/store actions must match the color buffer count", nameof(setup));
        for (var index = 0; index < setup.color.Length; index++)
            if (setup.colorLoad[index] != RenderBufferLoadAction.Load || setup.colorStore[index] != RenderBufferStoreAction.Store)
                throw new NotSupportedException($"Graphics.SetRenderTarget: color buffer {index} supports only Load and Store actions");
        if (setup.depthLoad != RenderBufferLoadAction.Load || setup.depthStore != RenderBufferStoreAction.Store)
            throw new NotSupportedException("Graphics.SetRenderTarget: the depth buffer supports only Load and Store actions");
        SetRenderTarget(setup.color.ToArray(), setup.depth, setup.mipLevel, setup.cubemapFace, setup.depthSlice);
    }

    public static void SetRenderTarget(RenderBuffer colorBuffer, RenderBuffer depthBuffer, int mipLevel) =>
        SetRenderTarget([colorBuffer], depthBuffer, mipLevel, CubemapFace.Unknown, 0);

    public static void SetRenderTarget(RenderBuffer colorBuffer, RenderBuffer depthBuffer, int mipLevel, CubemapFace face) =>
        SetRenderTarget([colorBuffer], depthBuffer, mipLevel, face, 0);

    public static void SetRenderTarget(RenderBuffer colorBuffer, RenderBuffer depthBuffer, int mipLevel, CubemapFace face, int depthSlice) =>
        SetRenderTarget([colorBuffer], depthBuffer, mipLevel, face, depthSlice);

    public static void SetRenderTarget(RenderBuffer[] colorBuffers, RenderBuffer depthBuffer)
    {
        ArgumentNullException.ThrowIfNull(colorBuffers);
        SetRenderTarget(colorBuffers.ToArray(), depthBuffer, 0, CubemapFace.Unknown, 0);
    }

    private static void SetRenderTarget(RenderBuffer[] colors, RenderBuffer depth, int mipLevel, CubemapFace face, int depthSlice)
    {
        DisunityHost.RequireMainThread("Graphics.SetRenderTarget");
        const string member = "Graphics.SetRenderTarget";
        if (mipLevel < 0) throw new ArgumentOutOfRangeException(nameof(mipLevel), "mip level cannot be negative");
        if (!Enum.IsDefined(face)) throw new ArgumentOutOfRangeException(nameof(face), face, "invalid cube face");
        if (depthSlice < 0) throw new ArgumentOutOfRangeException(nameof(depthSlice), "depth slice cannot be negative");
        var (textures, depthTexture) = Camera.ResolveTargetBuffers(colors, depth, member);
        var targets = textures.Select(texture => CommandTarget.ForRenderBuffer(texture, mipLevel, (int)face, depthSlice).ToNative()).ToArray();
        DisunityTargetRef? depthTarget = depthTexture is null ? null
            : CommandTarget.ForRenderBuffer(depthTexture, mipLevel, (int)face, depthSlice).ToNative();
        WorldGraphics.RecordSetRenderTarget(targets, depthTarget, (uint)mipLevel, (int)face, depthSlice);
        RenderTexture.active = textures[0];
        _activeColorBuffers = colors;
        _activeDepthBuffer = depth;
    }

    public static void SetRenderTarget(RenderTexture rt, int mipLevel, CubemapFace face, int depthSlice)
    {
        if (rt is { } target && target)
        {
            if (mipLevel < 0 || mipLevel >= target.mipmapCount)
                throw new ArgumentException($"Graphics.SetRenderTarget: mip level {mipLevel} is outside 0 to {target.mipmapCount - 1} of render texture '{target.name}'", nameof(mipLevel));
            if (depthSlice < 0 || depthSlice >= target.volumeDepth)
                throw new ArgumentException($"Graphics.SetRenderTarget: depth slice {depthSlice} is outside 0 to {target.volumeDepth - 1} of render texture '{target.name}'", nameof(depthSlice));
        }
        RenderTexture.active = rt ? rt : null;
    }
}
