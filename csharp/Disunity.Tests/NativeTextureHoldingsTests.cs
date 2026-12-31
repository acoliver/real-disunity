using Disunity.Hosting;
using UnityEngine;

/// <summary>Native copies remain accounted for after their managed textures change state.</summary>
internal static partial class NativeTextureHoldingsTests
{
    [ManagedTest("native-texture-holdings", Library = LibraryUse.Before, InFullRun = true, Order = 101, Members = ["NativeTextureHoldingsTests.Run"])]
    public static void Run()
    {
        DisunityHost.LoadWorld();
        try
        {
            StoredBytesAndReplacement();
            ReadabilityAndDestruction();
            CollectedAndUnstored();
            CollectionAfterStateChanges();
        }
        finally { DisunityHost.UnloadWorld(); }
        DisunityHost.LoadWorld();
        try { CheckUnchanged(Settled(), new()); NativeTextureHoldingsWorldTests.Run(); }
        finally { DisunityHost.UnloadWorld(); }
    }

    private static void StoredBytesAndReplacement()
    {
        var baseline = Settled();
        var texture = new Texture2D(2, 1, TextureFormat.RGBA32, false);
        var identity = texture.RendererIdentity;
        texture.Apply();
        var first = ObserveStored(identity, 8, out var generation);
        CheckDelta(first, baseline, "native_textures|readable|alive", 1, 8);
        Expect.That(texture.Resize(3, 1, TextureFormat.RGBA32, false), "resize updates the existing texture identity");
        CheckUnchanged(ObserveSameStore(identity, 8, generation), first);
        var replaced = ApplyReplacement(texture, identity, generation);
        CheckDelta(replaced, baseline, "native_textures|readable|alive", 1, 12);
        CheckDelta(replaced, first, "native_textures|readable|alive", 0, 4);
        GC.KeepAlive(texture);
    }

    private static void ReadabilityAndDestruction()
    {
        var baseline = Settled();
        var texture = new Texture2D(2, 1, TextureFormat.RGBA32, false);
        _ = texture.RendererIdentity;
        texture.Apply(false, true);
        var unreadable = ReadPixelsTests.Observe(() => { });
        CheckDelta(unreadable, baseline, "native_textures|unreadable|alive", 1, 8);
        CheckDelta(unreadable, baseline, "native_textures|readable|alive", 0, 0);
        UnityEngine.Object.DestroyImmediate(texture);
        var destroyed = ReadPixelsTests.Observe(() => { });
        CheckDelta(destroyed, baseline, "native_textures|unreadable|destroyed", 1, 8);
        CheckDelta(destroyed, baseline, "native_textures|unreadable|alive", 0, 0);
        GC.KeepAlive(texture);
    }

    private static void CollectedAndUnstored()
    {
        var baseline = Settled();
        MakeCollectedTexture();
        var collected = Settled();
        CheckDelta(collected, baseline, "native_textures|readable|collected", 1, 8);
        CheckDelta(collected, baseline, "native_textures|readable|alive", 0, 0);
        var unstoredTexture = new Texture2D(1, 1, TextureFormat.RGBA32, false);
        var unstored = ReadPixelsTests.Observe(() => { });
        CheckUnchanged(unstored, collected);
        GC.KeepAlive(unstoredTexture);
        LayeredTexturesAreStored();
    }

    [System.Runtime.CompilerServices.MethodImpl(System.Runtime.CompilerServices.MethodImplOptions.NoInlining)]
    private static void MakeCollectedTexture()
    {
        var texture = new Texture2D(2, 1, TextureFormat.RGBA32, false);
        _ = texture.RendererIdentity;
        texture.Apply();
    }

    private static void DestroyedThenCollected()
    {
        var baseline = Settled();
        var texture = MakeDestroyedTexture();
        var collected = Settled();
        Expect.That(!texture.IsAlive, "the destroyed texture is collected");
        CheckDelta(collected, baseline, "native_textures|readable|destroyed", 1, 8);
        CheckDelta(collected, baseline, "native_textures|readable|collected", 0, 0);
    }

    [System.Runtime.CompilerServices.MethodImpl(System.Runtime.CompilerServices.MethodImplOptions.NoInlining)]
    private static WeakReference MakeDestroyedTexture()
    {
        var texture = new Texture2D(2, 1, TextureFormat.RGBA32, false);
        _ = texture.RendererIdentity;
        texture.Apply();
        UnityEngine.Object.DestroyImmediate(texture);
        return new WeakReference(texture);
    }

    /// <summary>Reads the totals after a collection, so textures an earlier part let go do not change state between two reads.</summary>
    private static Dictionary<string, (long Calls, long Value)> Settled()
    {
        GC.Collect();
        GC.WaitForPendingFinalizers();
        GC.Collect();
        return ReadPixelsTests.Observe(() => { });
    }

    private static void LayeredTexturesAreStored()
    {
        var baseline = Settled();
        var array = new Texture2DArray(2, 1, 2, TextureFormat.RGBA32, false);
        var arrayIdentity = array.RendererIdentity;
        array.Apply();
        var afterArray = ReadPixelsTests.Observe(() => { });
        CheckDelta(afterArray, baseline, "native_textures|readable|alive", 1, 16);

        var volume = new Texture3D(2, 1, 2, TextureFormat.RGBA32, false);
        var volumeIdentity = volume.RendererIdentity;
        volume.Apply();
        var afterVolume = ReadPixelsTests.Observe(() => { });
        CheckDelta(afterVolume, afterArray, "native_textures|readable|alive", 1, 16);
        var cube = new Cubemap(2, TextureFormat.RGBA32, false);
        _ = cube.RendererIdentity;
        var afterCube = ReadPixelsTests.Observe(() => { });
        CheckDelta(afterCube, afterVolume, "native_textures|unreadable|alive", 1, 96);
        CheckLayerReadability(array, arrayIdentity, volume, volumeIdentity, afterCube);
        GC.KeepAlive(array);
        GC.KeepAlive(volume);
        GC.KeepAlive(cube);
    }

    private static void CheckUnchanged(Dictionary<string, (long Calls, long Value)> current,
        Dictionary<string, (long Calls, long Value)> baseline)
    {
        foreach (var name in new[] {
            "native_textures|readable|alive", "native_textures|unreadable|alive",
            "native_textures|readable|collected", "native_textures|unreadable|collected",
            "native_textures|readable|destroyed", "native_textures|unreadable|destroyed"
        }) CheckDelta(current, baseline, name, 0, 0);
    }

    private static void CheckDelta(Dictionary<string, (long Calls, long Value)> current,
        Dictionary<string, (long Calls, long Value)> baseline, string name, long calls, long value)
    {
        var actual = current.GetValueOrDefault(name);
        var before = baseline.GetValueOrDefault(name);
        Expect.That(actual.Calls - before.Calls == calls && actual.Value - before.Value == value,
            $"{name}: expected delta calls={calls} value={value}, got calls={actual.Calls - before.Calls} value={actual.Value - before.Value}");
    }

    private static Dictionary<string, (long Calls, long Value)> ApplyReplacement(
        Texture2D texture, ulong identity, ulong generation)
    {
        texture.Apply();
        return ObserveSameStore(identity, 12, generation + 1);
    }

    private static Dictionary<string, (long Calls, long Value)> ObserveSameStore(
        ulong identity, uint length, ulong expectedGeneration)
    {
        var result = ObserveStored(identity, length, out var generation);
        Expect.Equal(expectedGeneration, generation, $"texture {identity} generation before observation");
        return result;
    }

    private static Dictionary<string, (long Calls, long Value)> ObserveStored(
        ulong identity, uint length, out ulong generation)
    {
        generation = StoredGeneration(identity, length);
        var result = ReadPixelsTests.Observe(() => { });
        Expect.Equal(generation, StoredGeneration(identity, length), $"observing texture {identity} must not publish it");
        return result;
    }

    private static unsafe ulong StoredGeneration(ulong identity, uint length)
    {
        var info = new Disunity.Native.DisunityTextureInfo();
        DisunityHost.ThrowIfError(Disunity.Native.NativeBindings.disunity_texture_read(
            DisunityHost.WorldHandle, identity, &info, null, 0));
        Expect.That(info.present == 1 && info.identity == identity && info.generation != 0,
            $"the world must hold texture {identity}");
        Expect.Equal(length, info.length, $"native length of texture {identity}");
        return info.generation;
    }

    private static void CheckLayerReadability(Texture2DArray array, ulong arrayIdentity,
        Texture3D volume, ulong volumeIdentity, Dictionary<string, (long Calls, long Value)> before)
    {
        // Equal byte counts alone cannot tell which of these two stores changed.
        Expect.That(arrayIdentity != volumeIdentity && array.isReadable && volume.isReadable,
            "the two readable layers start with distinct identities");
        var arrayGeneration = StoredGeneration(arrayIdentity, 16);
        var volumeGeneration = StoredGeneration(volumeIdentity, 16);
        array.SetPixels32([new Color32(255, 0, 0, 255), default], 1);
        Expect.Equal(arrayGeneration, StoredGeneration(arrayIdentity, 16), "array edit before Apply");
        array.Apply(false, true);
        Expect.That(!array.isReadable && volume.isReadable, "only the array dropped readability");
        var afterArray = ObserveSameStore(arrayIdentity, 16, arrayGeneration + 1);
        CheckReadabilityDrop(afterArray, before);
        Expect.Equal(volumeGeneration, StoredGeneration(volumeIdentity, 16), "array Apply left the volume alone");

        volume.SetPixel(0, 0, 1, Color.white);
        Expect.Equal(volumeGeneration, StoredGeneration(volumeIdentity, 16), "volume edit before Apply");
        volume.Apply(false, true);
        Expect.That(!array.isReadable && !volume.isReadable, "both textures dropped readability");
        var afterVolume = ObserveSameStore(volumeIdentity, 16, volumeGeneration + 1);
        CheckReadabilityDrop(afterVolume, afterArray);
        Expect.Equal(arrayGeneration + 1, StoredGeneration(arrayIdentity, 16), "volume Apply left the array alone");
    }

    private static void CheckReadabilityDrop(Dictionary<string, (long Calls, long Value)> current,
        Dictionary<string, (long Calls, long Value)> previous)
    {
        CheckDelta(current, previous, "native_textures|readable|alive", -1, -16);
        CheckDelta(current, previous, "native_textures|unreadable|alive", 1, 16);
        CheckDelta(current, previous, "native_textures|readable|collected", 0, 0);
        CheckDelta(current, previous, "native_textures|unreadable|collected", 0, 0);
        CheckDelta(current, previous, "native_textures|readable|destroyed", 0, 0);
        CheckDelta(current, previous, "native_textures|unreadable|destroyed", 0, 0);
    }
}
