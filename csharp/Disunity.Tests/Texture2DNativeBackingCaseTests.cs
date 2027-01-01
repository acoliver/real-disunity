using UnityEngine;

internal static class Texture2DNativeBackingCaseTests
{
    [ManagedTest("Texture2DNativeBackingTests.UnreadablePlanReleasesOnFirstStore", Library = LibraryUse.Before, InFullRun = true, Order = 35)]
    public static void UnreadablePlanReleasesOnFirstStore() => Texture2DNativeBackingTests.InWorld(Texture2DNativeBackingTests.UnreadablePlanReleasesOnFirstStore);

    [ManagedTest("Texture2DNativeBackingTests.ApplyReleasesOnlyWhenStored", Library = LibraryUse.Before, InFullRun = true, Order = 35)]
    public static void ApplyReleasesOnlyWhenStored() => Texture2DNativeBackingTests.InWorld(Texture2DNativeBackingTests.ApplyReleasesOnlyWhenStored);

    [ManagedTest("Texture2DNativeBackingTests.ReadableAndViewedTexturesKeepTheirArrays", Library = LibraryUse.Before, InFullRun = true, Order = 35)]
    public static void ReadableAndViewedTexturesKeepTheirArrays() => Texture2DNativeBackingTests.InWorld(Texture2DNativeBackingTests.ReadableAndViewedTexturesKeepTheirArrays);

    [ManagedTest("Texture2DNativeBackingTests.CloneReadsReleasedPixels", Library = LibraryUse.Before, InFullRun = true, Order = 35)]
    public static void CloneReadsReleasedPixels() => Texture2DNativeBackingTests.InWorld(Texture2DNativeBackingTests.CloneReadsReleasedPixels);

    [ManagedTest("Texture2DNativeBackingTests.DistanceFieldRestoresReleasedPixels", Library = LibraryUse.Before, InFullRun = true, Order = 35)]
    public static void DistanceFieldRestoresReleasedPixels() => Texture2DNativeBackingTests.InWorld(Texture2DNativeBackingTests.DistanceFieldRestoresReleasedPixels);

    [ManagedTest("Texture2DNativeBackingTests.PendingMipsAreStoredBeforeRelease", Library = LibraryUse.Before, InFullRun = true, Order = 35)]
    public static void PendingMipsAreStoredBeforeRelease() => Texture2DNativeBackingTests.InWorld(Texture2DNativeBackingTests.PendingMipsAreStoredBeforeRelease);

    [ManagedTest("Texture2DNativeBackingTests.ReinitializeAndResizeDoNotReadReleasedPixels", Library = LibraryUse.Before, InFullRun = true, Order = 35)]
    public static void ReinitializeAndResizeDoNotReadReleasedPixels() => Texture2DNativeBackingTests.InWorld(Texture2DNativeBackingTests.ReinitializeAndResizeDoNotReadReleasedPixels);

    [ManagedTest("Texture2DNativeBackingTests.ReleasedTextureSurvivesWorldReload", Library = LibraryUse.Before, InFullRun = true, Order = 35)]
    public static void ReleasedTextureSurvivesWorldReload() => Texture2DNativeBackingTests.InWorld(Texture2DNativeBackingTests.ReleasedTextureSurvivesWorldReload);

    [ManagedTest("Texture2DNativeBackingTests.ReleasedTrackingIsWeak", Library = LibraryUse.Before, InFullRun = true, Order = 35)]
    public static void ReleasedTrackingIsWeak() => Texture2DNativeBackingTests.InWorld(Texture2DNativeBackingTests.ReleasedTrackingIsWeak);
}
