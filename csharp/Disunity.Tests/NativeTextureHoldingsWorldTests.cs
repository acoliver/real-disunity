using Disunity.Hosting;
using Disunity.Native;
using UnityEngine;

internal static class NativeTextureHoldingsWorldTests
{
    internal static void Run()
    {
        CheckKeptTexture(unreadable: false);
        CommandBufferMeshLifecycleTests.ReloadWorld();
        CheckKeptTexture(unreadable: true);
    }

    private static void CheckKeptTexture(bool unreadable)
    {
        CheckStock(ReadPixelsTests.Observe(() => { }), null);
        var texture = new Texture2D(2, 1, TextureFormat.RGBA32, false);
        texture.Apply(false, unreadable);
        Expect.Equal(!unreadable, texture.isReadable, "readability in the original world");
        var identity = texture.RendererIdentity;
        var category = unreadable ? "unreadable" : "readable";
        CheckStableStock(identity, category);

        CommandBufferMeshLifecycleTests.ReloadWorld();
        // Reading RendererIdentity here would publish the bytes we are testing for absence.
        CheckAbsent(identity);
        CheckStock(ReadPixelsTests.Observe(() => { }), null);
        CheckAbsent(identity);

        Expect.Equal(identity, texture.RendererIdentity, "identity on first use in the new world");
        CheckStableStock(identity, category);
        Expect.Equal(identity, texture.RendererIdentity, "identity on repeated use");
        CheckStableStock(identity, category);
        Expect.Equal(!unreadable, texture.isReadable, "readability after reuse");
        GC.KeepAlive(texture);
    }

    private static void CheckStableStock(ulong identity, string category)
    {
        CheckStored(identity);
        for (var read = 0; read < 2; read++)
        {
            CheckStock(ReadPixelsTests.Observe(() => { }), category);
            CheckStored(identity);
        }
    }

    private static void CheckStock(Dictionary<string, (long Calls, long Value)> stock, string? liveCategory)
    {
        foreach (var state in new[] { "readable", "unreadable" })
        foreach (var life in new[] { "alive", "collected", "destroyed" })
        {
            var name = $"native_textures|{state}|{life}";
            var expected = state == liveCategory && life == "alive" ? (Calls: 1L, Value: 8L) : (Calls: 0L, Value: 0L);
            var actual = stock.GetValueOrDefault(name);
            Expect.That(actual == expected, $"{name}: expected calls={expected.Calls} value={expected.Value}, got calls={actual.Calls} value={actual.Value}");
        }
    }

    private static unsafe DisunityTextureInfo Metadata(ulong identity)
    {
        var info = new DisunityTextureInfo();
        DisunityHost.ThrowIfError(NativeBindings.disunity_texture_read(
            DisunityHost.WorldHandle, identity, &info, null, 0));
        Expect.Equal(identity, info.identity, "identity returned by the native texture query");
        return info;
    }

    private static void CheckAbsent(ulong identity) =>
        Expect.Equal(0u, Metadata(identity).present, $"presence of texture {identity} before reuse");

    private static void CheckStored(ulong identity)
    {
        var info = Metadata(identity);
        Expect.Equal(1u, info.present, $"presence of texture {identity}");
        Expect.Equal(8u, info.length, $"native length of texture {identity}");
        Expect.Equal(1UL, info.generation, $"native generation of texture {identity}");
    }
}
