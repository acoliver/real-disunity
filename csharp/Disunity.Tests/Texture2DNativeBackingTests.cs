using Disunity.Hosting;
using Disunity.Native;
using UnityEngine;
using UnityEngine.Rendering;

internal static class Texture2DNativeBackingTests
{
    [ManagedTest("Texture2DNativeBackingTests.EmptyTextures", Library = LibraryUse.Before, InFullRun = true, Order = 35)]
    public static void EmptyTextures() => InWorld(EmptyTextureCases);

    internal static void InWorld(Action test)
    {
        DisunityHost.LoadWorld();
        try { test(); }
        finally { if (DisunityHost.IsLoaded) DisunityHost.UnloadWorld(); }
    }

    private static void EmptyTextureCases()
    {
        var texture = new Texture2D(0, 0, TextureFormat.RGBA32, false, true);
        _ = texture.CloneAsset();
        texture.LoadRawTextureData(Array.Empty<byte>());
        Expect.Equal(0, texture.PixelBytes.Length, "empty texture pixel bytes");
        var emptyUnreadable = new Texture2D(0, 0, TextureFormat.RGBA32, false, true);
        emptyUnreadable.Apply(false, true);
        _ = emptyUnreadable.CloneAsset();
        Expect.Equal(0, emptyUnreadable.PixelBytes.Length, "empty unreadable pixel bytes");
        var unreadable = new Texture2D(2, 0, TextureFormat.RGBA32, false, true);
        unreadable.Apply(false, true);
        _ = unreadable.CloneAsset();
        unreadable.Reinitialize(0, 0);
        _ = unreadable.CloneAsset();
        EmptyUnreadableReinitializeCloneSurvivesReload();
        var alive = new Texture2D(0, 0, TextureFormat.RGBA32, false, true);
        _ = alive.RendererIdentity;
        DisunityHost.UnloadWorld();
        DisunityHost.LoadWorld();
        _ = alive.RendererIdentity;
        Expect.That(alive.HasManagedPixelData, "empty texture stays managed over world unload and load");
    }

    private static void EmptyUnreadableReinitializeCloneSurvivesReload()
    {
        var texture = TextureWithPixels();
        _ = texture.RendererIdentity;
        texture.Apply(false, true);
        Expect.That(!HasArray(texture), "stored unreadable texture releases its pixels before empty reinitialize");
        texture.Reinitialize(0, 0);
        _ = texture.CloneAsset();
        DisunityHost.UnloadWorld();
        DisunityHost.LoadWorld();
        _ = texture.RendererIdentity;
        Expect.That(texture.width == 0 && texture.height == 0 && texture.HasManagedPixelData,
            "empty reinitialized texture remains valid through clone and world reload");
    }

    [ManagedTest("Texture2DNativeBackingTests.UnreadablePlanReleasesOnFirstStore", Library = LibraryUse.Before, InFullRun = true, Order = 35)]
    public static void UnreadablePlanReleasesOnFirstStore() => InWorld(UnreadablePlanReleasesOnFirstStoreCase);

    private static void UnreadablePlanReleasesOnFirstStoreCase()
    {
        var texture = Texture2D.FromPlayer("plan", new PlayerTexture(2, 1, (int)TextureFormat.RGBA32, 1, true, false, 8));
        var expected = new byte[] { 11, 22, 33, 44, 55, 66, 77, 88 };
        expected.CopyTo(texture.PixelBytes);
        var identity = texture.RendererIdentity;
        Expect.That(!HasArray(texture), "an unreadable planned texture drops its managed array on first store");
        Expect.Sequence(expected, Read(identity).Bytes, "the first native store keeps the original plan pixels");
    }

    [ManagedTest("Texture2DNativeBackingTests.ApplyReleasesOnlyWhenStored", Library = LibraryUse.Before, InFullRun = true, Order = 35)]
    public static void ApplyReleasesOnlyWhenStored() => InWorld(ApplyReleasesOnlyWhenStoredCase);

    private static void ApplyReleasesOnlyWhenStoredCase()
    {
        var stored = TextureWithPixels();
        var identity = stored.RendererIdentity;
        stored.Apply(false, true);
        Expect.That(!HasArray(stored), "Apply releases an already stored unreadable texture");
        Expect.Sequence(new byte[] { 1, 2, 3, 4, 5, 6, 7, 8 }, Read(identity).Bytes, "Apply stores bytes before releasing them");
        var waiting = TextureWithPixels();
        waiting.Apply(false, true);
        Expect.That(HasArray(waiting), "an unreadable texture without a native store keeps its array");
        var waitingIdentity = waiting.RendererIdentity;
        Expect.That(!HasArray(waiting), "the first store releases an already unreadable texture");
        Expect.Sequence(new byte[] { 1, 2, 3, 4, 5, 6, 7, 8 }, Read(waitingIdentity).Bytes, "first store preserves the waiting bytes");
    }

    [ManagedTest("Texture2DNativeBackingTests.ReadableAndViewedTexturesKeepTheirArrays", Library = LibraryUse.Before, InFullRun = true, Order = 35)]
    public static void ReadableAndViewedTexturesKeepTheirArrays() => InWorld(ReadableAndViewedTexturesKeepTheirArraysCase);

    private static void ReadableAndViewedTexturesKeepTheirArraysCase()
    {
        var readable = TextureWithPixels();
        _ = readable.RendererIdentity;
        Expect.That(HasArray(readable), "a readable stored texture keeps its managed array");
        var viewed = TextureWithPixels();
        var view = viewed.GetRawTextureData<byte>();
        _ = viewed.RendererIdentity;
        viewed.Apply(false, true);
        Expect.That(HasArray(viewed), "a texture with an issued NativeArray view keeps its managed array");
        Expect.Sequence(new byte[] { 1, 2, 3, 4, 5, 6, 7, 8 }, view.ToArray(), "an issued view remains valid after unreadability");
        var retiredViewTexture = TextureWithPixels();
        var retiredView = retiredViewTexture.GetRawTextureData<byte>();
        retiredViewTexture.Reinitialize(2, 1);
        _ = retiredViewTexture.RendererIdentity;
        retiredViewTexture.Apply(false, true);
        Expect.That(HasArray(retiredViewTexture) && retiredView[0] == 1, "a view into a retired array prevents release and remains valid");
    }

    [ManagedTest("Texture2DNativeBackingTests.CloneReadsReleasedPixels", Library = LibraryUse.Before, InFullRun = true, Order = 35)]
    public static void CloneReadsReleasedPixels() => InWorld(CloneReadsReleasedPixelsCase);

    private static void CloneReadsReleasedPixelsCase()
    {
        var texture = TextureWithPixels();
        texture.wrapModeU = TextureWrapMode.Clamp;
        texture.filterMode = FilterMode.Point;
        _ = texture.RendererIdentity;
        texture.Apply(false, true);
        var copy = (Texture2D)texture.CloneAsset();
        Expect.That(!HasArray(texture), "cloning leaves the original released");
        Expect.Sequence(new byte[] { 1, 2, 3, 4, 5, 6, 7, 8 }, copy.PixelBytes.ToArray(), "clone copies released pixels");
        Expect.That(copy.wrapModeU == texture.wrapModeU && copy.filterMode == texture.filterMode && copy.isReadable == texture.isReadable,
            "clone preserves sampler and readability");
    }

    [ManagedTest("Texture2DNativeBackingTests.DistanceFieldRestoresReleasedPixels", Library = LibraryUse.Before, InFullRun = true, Order = 35)]
    public static void DistanceFieldRestoresReleasedPixels() => InWorld(DistanceFieldRestoresReleasedPixelsCase);

    private static void DistanceFieldRestoresReleasedPixelsCase()
    {
        var texture = TextureWithPixels();
        var identity = texture.RendererIdentity;
        texture.Apply(false, true);
        texture.MarkDistanceField(3);
        Expect.That(!HasArray(texture), "distance-field publication releases its temporary managed copy again");
        Expect.That(Read(identity).Info.distance_spread == 3, "distance-field publication stores the new spread");
        Expect.Sequence(new byte[] { 1, 2, 3, 4, 5, 6, 7, 8 }, Read(identity).Bytes, "distance-field restorage preserves pixels");
    }

    [ManagedTest("Texture2DNativeBackingTests.PendingMipsAreStoredBeforeRelease", Library = LibraryUse.Before, InFullRun = true, Order = 35)]
    public static void PendingMipsAreStoredBeforeRelease() => InWorld(PendingMipsAreStoredBeforeReleaseCase);

    private static void PendingMipsAreStoredBeforeReleaseCase()
    {
        var texture = new Texture2D(4, 4, TextureFormat.RGBA32, 3, true);
        texture.SetPixels32(Enumerable.Range(0, 16).Select(i => new Color32((byte)i, 0, 0, 255)).ToArray());
        var identity = texture.RendererIdentity;
        texture.Apply(true, true);
        Expect.That(!HasArray(texture), "mip generation finishes before the array is released");
        var stored = Read(identity);
        Expect.That(stored.Info.mips == 3 && stored.Bytes.Length == 84, "all requested mip levels are stored");
        Expect.That(stored.Bytes[64] == 2 && stored.Bytes[68] == 4, $"generated mip bytes are stored after the base level: {stored.Bytes[64]}, {stored.Bytes[68]}");
    }

    [ManagedTest("Texture2DNativeBackingTests.ReinitializeAndResizeDoNotReadReleasedPixels", Library = LibraryUse.Before, InFullRun = true, Order = 35)]
    public static void ReinitializeAndResizeDoNotReadReleasedPixels() => InWorld(ReinitializeAndResizeDoNotReadReleasedPixelsCase);

    private static void ReinitializeAndResizeDoNotReadReleasedPixelsCase()
    {
        var reinitialized = TextureWithPixels();
        _ = reinitialized.RendererIdentity;
        reinitialized.Apply(false, true);
        reinitialized.Reinitialize(1, 1);
        Expect.Sequence(new byte[4], reinitialized.PixelBytes.ToArray(), "reinitializing a released texture allocates fresh zeroed pixels");
        var resized = TextureWithPixels();
        _ = resized.RendererIdentity;
        resized.Apply(false, true);
        resized.Resize(1, 1);
        Expect.Sequence(new byte[4], resized.PixelBytes.ToArray(), "resizing a released texture allocates fresh zeroed pixels");
    }

    [ManagedTest("Texture2DNativeBackingTests.ReleasedTextureSurvivesWorldReload", Library = LibraryUse.Before, InFullRun = true, Order = 35)]
    public static void ReleasedTextureSurvivesWorldReload() => InWorld(ReleasedTextureSurvivesWorldReloadCase);

    private static void ReleasedTextureSurvivesWorldReloadCase()
    {
        var texture = TextureWithPixels();
        texture.wrapModeV = TextureWrapMode.Mirror;
        var identity = texture.RendererIdentity;
        texture.Apply(false, true);
        DisunityHost.UnloadWorld();
        DisunityHost.LoadWorld();
        var nextIdentity = texture.RendererIdentity;
        Expect.That(nextIdentity == identity && !HasArray(texture), "world reload preserves identity and released state");
        var stored = Read(identity);
        Expect.Sequence(new byte[] { 1, 2, 3, 4, 5, 6, 7, 8 }, stored.Bytes, "world reload restores the same pixels");
        Expect.That(stored.Sampler.wrap_v == (uint)TextureWrapMode.Mirror, "world reload restores the sampler");
    }

    [ManagedTest("Texture2DNativeBackingTests.ReleasedTrackingIsWeak", Library = LibraryUse.Before, InFullRun = true, Order = 35)]
    public static void ReleasedTrackingIsWeak() => InWorld(ReleasedTrackingIsWeakCase);

    private static void ReleasedTrackingIsWeakCase()
    {
        var weak = MakeReleasedWeakReference();
        for (var attempt = 0; attempt < 3 && weak.IsAlive; attempt++)
        {
            GC.Collect();
            GC.WaitForPendingFinalizers();
            GC.Collect();
        }
        Expect.That(!weak.IsAlive, "released-texture tracking does not retain the texture");
    }

    internal static WeakReference MakeReleasedWeakReference()
    {
        var texture = TextureWithPixels();
        _ = texture.RendererIdentity;
        texture.Apply(false, true);
        return new WeakReference(texture);
    }

    internal static Texture2D TextureWithPixels()
    {
        var texture = new Texture2D(2, 1, TextureFormat.RGBA32, false, true);
        texture.PixelBytes[0] = 1;
        texture.PixelBytes[1] = 2;
        texture.PixelBytes[2] = 3;
        texture.PixelBytes[3] = 4;
        texture.PixelBytes[4] = 5;
        texture.PixelBytes[5] = 6;
        texture.PixelBytes[6] = 7;
        texture.PixelBytes[7] = 8;
        return texture;
    }

    internal static bool HasArray(Texture2D texture) => texture.HasManagedPixelData;

    private static unsafe (DisunityTextureInfo Info, byte[] Bytes, DisunitySampler Sampler) Read(ulong identity)
    {
        var info = new DisunityTextureInfo();
        DisunityHost.ThrowIfError(NativeBindings.disunity_texture_read(DisunityHost.WorldHandle, identity, &info, null, 0));
        var bytes = new byte[info.length];
        fixed (byte* pointer = bytes)
            DisunityHost.ThrowIfError(NativeBindings.disunity_texture_read(DisunityHost.WorldHandle, identity, &info, pointer, info.length));
        var sampler = new DisunitySampler();
        DisunityHost.ThrowIfError(NativeBindings.disunity_texture_sampler_read(DisunityHost.WorldHandle, identity, &sampler));
        return (info, bytes, sampler);
    }
}
