internal static class ManagedTestGroups
{
    [ManagedTest("object-liveness", Library = LibraryUse.Before, Early = true,
        Members = new string[] {"ObjectLivenessTests.Run", "ObjectModelTests.Run", "DeferredDestroyTests.Run", "ComponentDestroyTests.Run"})]
    internal static void ObjectLiveness()
    {
        ObjectLivenessTests.Run();
        ObjectModelTests.Run();
        DeferredDestroyTests.Run();
        ComponentDestroyTests.Run();
    }

    [ManagedTest("shadow-casters", Library = LibraryUse.Before, Early = true,
        Members = new string[] {"ShadowCasterCacheTests.Run", "ShadowCasterTests.Run"})]
    internal static void ShadowCasters()
    {
        ShadowCasterCacheTests.Run();
        ShadowCasterTests.Run();
    }

    [ManagedTest("compression-reads", Library = LibraryUse.None, Members = new string[] {"CompressionReadTests.Run"})]
    internal static void CompressionReads() => CompressionReadTests.Run();

    [ManagedTest("screen-identity", Library = LibraryUse.None, Members = new string[] {"ScreenTests.Run"})]
    internal static void ScreenIdentity()
    {
        Disunity.Hosting.DisunityHost.ConfigurePlayer(Disunity.Hosting.PlayerEnvironment.Default);
        ScreenTests.Run();
    }

    [ManagedTest("player-scene-sprites", Library = LibraryUse.After, Members = new string[] {"PlayerSceneSpriteTests.Run"})]
    internal static void PlayerSceneSprites() => PlayerSceneSpriteTests.Run();

    [ManagedTest("brg-split-visibility", Library = LibraryUse.Before, TypedGraphics = true, Members = new string[] {"BatchRendererGroupDrawTests.Run"})]
    internal static void BrgSplitVisibility() => BatchRendererGroupDrawTests.Run();

    [ManagedTest("camera-registry", Library = LibraryUse.Before, Members = new string[] {"CameraRegistryTests.Run"})]
    internal static void CameraRegistry() => CameraRegistryTests.Run();

    [ManagedTest("render-object-roster", Library = LibraryUse.Before, Members = new string[] {"RenderObjectCallbackTests.Run"})]
    internal static void RenderObjectRoster() => RenderObjectCallbackTests.Run();

    [ManagedTest("lifecycle-teardown", Library = LibraryUse.Before,
        Members = new string[] {"UiDestroyLifecycleTests.Run", "ClipDestroyCanvasTests.Run", "CleanupDestroyCanvasTests.Run", "DestroyDisableOrderTests.Run", "UiTeardownRegistryTests.Run"})]
    internal static void LifecycleTeardown()
    {
        UiDestroyLifecycleTests.Run();
        ClipDestroyCanvasTests.Run();
        CleanupDestroyCanvasTests.Run();
        DestroyDisableOrderTests.Run();
        UiTeardownRegistryTests.Run();
    }
}
