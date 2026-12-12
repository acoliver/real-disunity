using Disunity.Hosting;
using UnityEngine;

/// <summary>Shader globals outlive a world, but a texture global names something only that world held: a texture asset's
/// stored bytes and a render texture's world id die with it. A world loaded after one that ended with such a global set starts
/// with no texture global, while the other globals are still sent to it.</summary>
internal static class WorldGlobalTextureTests
{
    private const uint Global = 1, GlobalLink = 1;
    private const uint HasFloat = 1, HasTexture = 16;

    [ManagedTest("WorldGlobalTextureTests.Run", Library = LibraryUse.Before, InFullRun = true, Order = 135)]
    public static void Run()
    {
        DisunityHost.LoadWorld();
        try
        {
            ANewWorldStartsWithoutTheTextureGlobalsOfTheLastOne();
            Console.WriteLine("PASS: a world loaded after one that ended with texture globals set holds none of them, managed or in the world, and still receives the scalar globals");
        }
        finally
        {
            Shader.SetGlobalFloat("_WgScalar", 0);
            DisunityHost.UnloadWorld();
        }
    }

    private static void ANewWorldStartsWithoutTheTextureGlobalsOfTheLastOne()
    {
        var asset = new Texture2D(2, 2);
        var target = new RenderTexture(8, 8, 0, RenderTextureFormat.ARGB32);
        target.Create();
        Shader.SetGlobalTexture("_WgAsset", asset);
        Shader.SetGlobalTexture("_WgTarget", target);
        Shader.SetGlobalFloat("_WgScalar", 3);
        Expect.That((WorldGraphicsTests.Read(Global, GlobalLink, "_WgAsset").present & HasTexture) != 0, "the world holds the texture asset global before it unloads");

        DisunityHost.UnloadWorld();
        DisunityHost.LoadWorld();

        Expect.That(Shader.GetGlobalTexture("_WgAsset") is null && Shader.GetGlobalTexture("_WgTarget") is null, "no managed texture global survives the unload");
        foreach (var name in new[] { "_WgAsset", "_WgTarget" })
            Expect.That((WorldGraphicsTests.Read(Global, GlobalLink, name).present & HasTexture) == 0, $"the new world holds no {name}");
        var scalar = WorldGraphicsTests.Read(Global, GlobalLink, "_WgScalar");
        Expect.That((scalar.present & HasFloat) != 0 && scalar.float_value == 3, "a scalar global is still sent to the new world");
    }
}
