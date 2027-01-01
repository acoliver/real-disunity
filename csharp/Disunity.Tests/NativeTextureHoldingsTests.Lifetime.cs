using UnityEngine;

internal static partial class NativeTextureHoldingsTests
{
    private static void CollectionAfterStateChanges()
    {
        DestroyedThenCollected();
        CheckUnreadableAfterCollection(MakeUnreadableCollectedTexture, 12);
        CheckUnreadableAfterCollection(MakeUnreadableCollectedArray, 16);
        CheckUnreadableAfterCollection(MakeUnreadableCollectedVolume, 24);
        CheckUnreadableAfterCollection(MakeUnreadableDestroyedTexture, 8, destroyed: true);
    }

    private static void CheckUnreadableAfterCollection(Func<WeakReference> makeTexture, long bytes, bool destroyed = false)
    {
        var baseline = Settled();
        // Do not let an observation of the live object teach the profiler its final readability.
        var texture = makeTexture();
        var collected = Settled();
        Expect.That(!texture.IsAlive, $"the {bytes}-byte texture was collected before inspection");
        CheckDelta(collected, baseline, "native_textures|unreadable|collected", destroyed ? 0 : 1, destroyed ? 0 : bytes);
        CheckDelta(collected, baseline, "native_textures|unreadable|destroyed", destroyed ? 1 : 0, destroyed ? bytes : 0);
        CheckDelta(collected, baseline, "native_textures|readable|collected", 0, 0);
        CheckDelta(collected, baseline, "native_textures|readable|destroyed", 0, 0);
        CheckDelta(collected, baseline, "native_textures|readable|alive", 0, 0);
        CheckDelta(collected, baseline, "native_textures|unreadable|alive", 0, 0);
        CheckUnchanged(ReadPixelsTests.Observe(() => { }), collected);
    }

    [System.Runtime.CompilerServices.MethodImpl(System.Runtime.CompilerServices.MethodImplOptions.NoInlining)]
    private static WeakReference MakeUnreadableCollectedTexture()
    {
        var texture = new Texture2D(3, 1, TextureFormat.RGBA32, false);
        _ = texture.RendererIdentity;
        texture.Apply(false, true);
        return new WeakReference(texture);
    }

    [System.Runtime.CompilerServices.MethodImpl(System.Runtime.CompilerServices.MethodImplOptions.NoInlining)]
    private static WeakReference MakeUnreadableCollectedArray()
    {
        var texture = new Texture2DArray(2, 1, 2, TextureFormat.RGBA32, false);
        _ = texture.RendererIdentity;
        texture.Apply(false, true);
        return new WeakReference(texture);
    }

    [System.Runtime.CompilerServices.MethodImpl(System.Runtime.CompilerServices.MethodImplOptions.NoInlining)]
    private static WeakReference MakeUnreadableCollectedVolume()
    {
        var texture = new Texture3D(2, 1, 3, TextureFormat.RGBA32, false);
        _ = texture.RendererIdentity;
        texture.Apply(false, true);
        return new WeakReference(texture);
    }

    [System.Runtime.CompilerServices.MethodImpl(System.Runtime.CompilerServices.MethodImplOptions.NoInlining)]
    private static WeakReference MakeUnreadableDestroyedTexture()
    {
        var texture = new Texture2D(2, 1, TextureFormat.RGBA32, false);
        _ = texture.RendererIdentity;
        texture.Apply(false, true);
        UnityEngine.Object.DestroyImmediate(texture);
        return new WeakReference(texture);
    }
}
