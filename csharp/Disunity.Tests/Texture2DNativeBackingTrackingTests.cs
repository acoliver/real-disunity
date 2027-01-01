using Disunity.Hosting;
using UnityEngine;

internal static class Texture2DNativeBackingTrackingTests
{
    [ManagedTest("Texture2DNativeBackingTrackingTests.TrackingDoesNotGrow", Library = LibraryUse.Before, InFullRun = true, Order = 35)]
    public static void TrackingDoesNotGrow() => Texture2DNativeBackingTests.InWorld(TrackingDoesNotGrowCase);

    [ManagedTest("Texture2DNativeBackingTrackingTests.MultipleReclaimsContinue", Library = LibraryUse.Before, InFullRun = true, Order = 35)]
    public static void MultipleReclaimsContinue() => Texture2DNativeBackingTests.InWorld(MultipleReclaimsContinueCase);

    [ManagedTest("Texture2DNativeBackingTrackingTests.PurgeVisitsAreBounded", Library = LibraryUse.Before, InFullRun = true, Order = 35)]
    public static void PurgeVisitsAreBounded() => Texture2DNativeBackingTests.InWorld(PurgeVisitsAreBoundedCase);

    private static void TrackingDoesNotGrowCase()
    {
        for (var index = 0; index < 96; index++)
        {
            Texture2DNativeBackingTests.MakeReleasedWeakReference();
            if (index % 16 == 15) { GC.Collect(); GC.WaitForPendingFinalizers(); GC.Collect(); }
        }
        var field = typeof(Texture2D).GetField("ReleasedTextures", System.Reflection.BindingFlags.NonPublic | System.Reflection.BindingFlags.Static)!;
        var entries = (System.Collections.ICollection)field.GetValue(null)!;
        Expect.That(entries.Count <= 32, $"tracking compacts at the initial threshold, got {entries.Count} entries");
    }

    private static void PurgeVisitsAreBoundedCase()
    {
        var counter = typeof(Texture2D).GetField("ReleasedTexturePurgeVisits", System.Reflection.BindingFlags.NonPublic | System.Reflection.BindingFlags.Static);
        Expect.That(counter is not null, "debug purge-visit counter is available");
        counter!.SetValue(null, 0);
        var textures = Enumerable.Range(0, 320).Select(_ => Texture2DNativeBackingTests.TextureWithPixels()).ToArray();
        foreach (var texture in textures) { _ = texture.RendererIdentity; texture.Apply(false, true); }
        var visits = (int)counter.GetValue(null)!;
        Expect.That(visits <= textures.Length * 2, $"purge scans remain proportional to registrations, visited {visits} entries");
    }

    private static void MultipleReclaimsContinueCase()
    {
        var textures = Enumerable.Range(0, 3).Select(_ => Texture2DNativeBackingTests.TextureWithPixels()).ToArray();
        foreach (var texture in textures) { _ = texture.RendererIdentity; texture.Apply(false, true); }
        DisunityHost.UnloadWorld();
        Expect.That(textures.All(Texture2DNativeBackingTests.HasArray), "world unload reclaims every released texture");
        DisunityHost.LoadWorld();
    }
}
