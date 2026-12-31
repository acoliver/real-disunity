using Disunity.Hosting;
using Disunity.Native;
using UnityEngine;
using UnityEngine.Experimental.Rendering;
using UnityEngine.Tilemaps;

/// <summary>A texture outlives the world it was stored in. The world loaded next holds its bytes and sampler once something there
/// draws with it, under the identity it already has.</summary>
internal static class PlayerTextureWorldTests
{
    [ManagedTest("PlayerTextureWorldTests.Controls", Library = LibraryUse.Before, InFullRun = true, Order = 34)]
    public static void Controls() => InAWorld(() =>
    {
        var texture = TwoPixels();
        CommandBufferMeshLifecycleTests.ReloadWorld();
        ExpectStoredOnce(texture.RendererIdentity, texture.GetRawTextureData(), "a texture first used in the second world");
        Console.WriteLine("PASS: a texture made in one world and first used in the next is stored there");
    });

    [ManagedTest("PlayerTextureWorldTests.Kept", Library = LibraryUse.Before, InFullRun = true, Order = 34)]
    public static void Kept() => InAWorld(() =>
    {
        var texture = TwoPixels();
        var identity = texture.RendererIdentity;
        CommandBufferMeshLifecycleTests.ReloadWorld();
        Expect.That(Read(identity).Info.present == 0, "the new world holds nothing of the texture yet");
        Expect.Equal(identity, texture.RendererIdentity, "the identity of a texture kept across worlds");
        ExpectStoredOnce(identity, texture.GetRawTextureData(), "a 2D texture kept across worlds");
        Expect.Equal(identity, texture.RendererIdentity, "the identity asked for again");
        ExpectStoredOnce(identity, texture.GetRawTextureData(), "a 2D texture asked for twice");
        Console.WriteLine("PASS: a texture kept across an unloaded world is stored once in the world loaded next");
    });

    [ManagedTest("PlayerTextureWorldTests.Layered", Library = LibraryUse.Before, InFullRun = true, Order = 34)]
    public static void Layered() => InAWorld(() =>
    {
        var array = new Texture2DArray(2, 2, 3, TextureFormat.RGBA32, false);
        var cube = new Cubemap(2, GraphicsFormat.R8G8B8A8_UNorm, TextureCreationFlags.None);
        var volume = new Texture3D(2, 2, 2, TextureFormat.RGBA32, false);
        Fill(array.PixelBytes);
        Fill(cube.PixelBytes);
        Fill(volume.PixelBytes);
        (string Kind, Func<ulong> Identity, byte[] Bytes)[] kept =
        [
            ("array", () => array.RendererIdentity, array.PixelBytes.ToArray()),
            ("cubemap", () => cube.RendererIdentity, cube.PixelBytes.ToArray()),
            ("3D texture", () => volume.RendererIdentity, volume.PixelBytes.ToArray()),
        ];
        foreach (var texture in kept) texture.Identity();
        CommandBufferMeshLifecycleTests.ReloadWorld();
        var missing = kept.Where(texture => !Read(texture.Identity()).Bytes.SequenceEqual(texture.Bytes)).Select(texture => texture.Kind).ToArray();
        Expect.That(missing.Length == 0, $"kinds the new world does not hold: {string.Join(", ", missing)}");
        Console.WriteLine("PASS: an array, a cubemap and a 3D texture kept across worlds are stored in the world loaded next");
    });

    [ManagedTest("PlayerTextureWorldTests.Material", Library = LibraryUse.Before, InFullRun = true, Order = 34)]
    public static void KeptMaterial() => InAWorld(() =>
    {
        var texture = TwoPixels();
        var material = new Material(DisunityHost.RegisterShader("Test/KeptTexture"));
        material.SetTexture("_Kept", texture);
        Expect.That(material.WorldLink.Id != 0, "the first world has the material");
        var identity = texture.StoredIdentity;
        ExpectStoredOnce(identity, texture.GetRawTextureData(), "the material's texture in the first world");
        CommandBufferMeshLifecycleTests.ReloadWorld();
        Expect.That(material.WorldLink.Id != 0, "the second world has the material");
        ExpectStoredOnce(identity, texture.GetRawTextureData(), "the texture of a material kept across worlds");
        Console.WriteLine("PASS: a material kept across worlds brings its texture into the world loaded next");
    });

    [ManagedTest("PlayerTextureWorldTests.Sampler", Library = LibraryUse.Before, InFullRun = true, Order = 34)]
    public static void KeptSampler() => InAWorld(() =>
    {
        var texture = TwoPixels();
        var identity = texture.RendererIdentity;
        CommandBufferMeshLifecycleTests.ReloadWorld();
        texture.filterMode = FilterMode.Point;
        texture.wrapMode = TextureWrapMode.Clamp;
        Expect.Equal(identity, texture.RendererIdentity, "the identity after the sampler changed");
        var sampler = ReadSampler(identity);
        Expect.That(sampler.present == 1, "the new world does not hold the sampler of a texture kept across worlds");
        Expect.That(sampler.filter == 0 && sampler.wrap_u == 1 && sampler.wrap_v == 1, "the new world holds the sampler as it is now");
        Console.WriteLine("PASS: a sampler changed before the texture is used in the new world is stored with it");
    });

    [ManagedTest("PlayerTextureWorldTests.Sprite", Library = LibraryUse.Before, InFullRun = true, Order = 34)]
    public static void KeptSprite() => InAWorld(() =>
    {
        var texture = TwoPixels();
        var sprite = Sprite.Create(texture, new Rect(0, 0, 2, 1), Vector2.zero);
        var identity = texture.StoredIdentity;
        ExpectStoredOnce(identity, texture.GetRawTextureData(), "the sprite's texture in the first world");
        CommandBufferMeshLifecycleTests.ReloadWorld();
        new GameObject("Kept sprite").AddComponent<SpriteRenderer>().sprite = sprite;
        ExpectStoredOnce(identity, texture.GetRawTextureData(), "the texture of a sprite kept across worlds");
        Console.WriteLine("PASS: a sprite kept across worlds brings its texture into the world loaded next");
    });

    [ManagedTest("PlayerTextureWorldTests.Tilemap", Library = LibraryUse.Before, InFullRun = true, Order = 34)]
    public static void KeptTile() => InAWorld(() =>
    {
        var texture = TwoPixels();
        var sprite = Sprite.Create(texture, new Rect(0, 0, 2, 1), Vector2.zero);
        var identity = texture.StoredIdentity;
        ExpectStoredOnce(identity, texture.GetRawTextureData(), "the tile's texture in the first world");
        CommandBufferMeshLifecycleTests.ReloadWorld();
        var tilemap = new GameObject("Kept tile").AddComponent<Tilemap>();
        DisunityHost.SetTile(tilemap, 0, new TileDefinition(sprite, Color.white, TileColliderType.None, []));
        ExpectStoredOnce(identity, texture.GetRawTextureData(), "the texture of a tile kept across worlds");
        Console.WriteLine("PASS: a tile's sprite kept across worlds brings its texture into the world loaded next");
    });

    private static void InAWorld(Action test)
    {
        DisunityHost.LoadWorld();
        try { test(); }
        finally { DisunityHost.UnloadWorld(); }
    }

    private static Texture2D TwoPixels()
    {
        var texture = new Texture2D(2, 1, TextureFormat.RGBA32, false, true);
        texture.SetPixel(0, 0, new Color32(10, 20, 30, 40));
        texture.SetPixel(1, 0, new Color32(50, 60, 70, 80));
        return texture;
    }

    private static void Fill(Span<byte> bytes)
    {
        for (var index = 0; index < bytes.Length; index++) bytes[index] = (byte)(index + 1);
    }

    private static void ExpectStoredOnce(ulong identity, byte[] expected, string what)
    {
        var (info, bytes) = Read(identity);
        Expect.That(info.present == 1, $"{what}: the loaded world does not hold it");
        Expect.Sequence(expected, bytes, $"{what}: the stored bytes");
        Expect.That(info.generation == 1, $"{what}: stored {info.generation} times, expected once");
    }

    private static unsafe (DisunityTextureInfo Info, byte[] Bytes) Read(ulong identity)
    {
        var info = new DisunityTextureInfo();
        DisunityHost.ThrowIfError(NativeBindings.disunity_texture_read(DisunityHost.WorldHandle, identity, &info, null, 0));
        var bytes = new byte[info.length];
        fixed (byte* pointer = bytes)
            DisunityHost.ThrowIfError(NativeBindings.disunity_texture_read(DisunityHost.WorldHandle, identity, &info, pointer, info.length));
        return (info, bytes);
    }

    private static unsafe DisunitySampler ReadSampler(ulong identity)
    {
        var sampler = new DisunitySampler();
        DisunityHost.ThrowIfError(NativeBindings.disunity_texture_sampler_read(DisunityHost.WorldHandle, identity, &sampler));
        return sampler;
    }
}
