using Disunity.Hosting;
using UnityEngine;
using UnityEngine.Rendering;

/// <summary>The casters of a rendered frame are gathered once however many culls ask for them, and a frame or a change to the
/// world's renderers makes the next shadow query gather again.</summary>
internal static class ShadowCasterCacheTests
{
    private sealed class CullTwicePipeline : RenderPipeline
    {
        protected override void Render(ScriptableRenderContext context, List<Camera> cameras)
        {
            foreach (var camera in cameras)
            {
                for (var pass = 0; pass < 2; pass++)
                {
                    if (!camera.TryGetCullingParameters(out var parameters)) continue;
                    context.Cull(ref parameters).GetShadowCasterBounds(0, out _);
                }
            }
        }
    }

    private sealed class CullTwiceAsset : RenderPipelineAsset
    {
        protected override RenderPipeline CreatePipeline() => new CullTwicePipeline();
    }

    [ManagedTest("ShadowCasterCacheTests.Run", Library = LibraryUse.Before, InFullRun = true, Order = 226)]

    public static void Run()
    {
        InFreshWorld(TwoCullsInOneFrameGatherOnce);
        Console.WriteLine("PASS: two culls in one frame, whatever their culling mask, share one gather of the shadow casters");
        InFreshWorld(ARendererAddedBetweenFramesIsSeen);
        Console.WriteLine("PASS: a renderer added between frames is a caster of the next frame's culls");
        InFreshWorld(ARendererAddedInsideTheFrameIsSeen);
        Console.WriteLine("PASS: a renderer added, and one destroyed, since the last gather changes the next gather");
        InFreshWorld(EachRenderedFrameGathersOnceAcrossItsCulls);
        Console.WriteLine("PASS: nested renders in one world frame reuse the gathered casters");
        InFreshWorld(TerrainCellCameraChangesReuseTheGather);
        Console.WriteLine("PASS: terrain-cell camera changes reuse the frame's shadow gather");
        InFreshWorld(GatherPinsCasterRecordsAndOrder);
        Console.WriteLine("PASS: shadow gathering preserves eligible caster bounds, modes, layers and order");
        InFreshWorld(ShadowGatherParity.MatchManagedGather);
        InFreshWorld(ShadowGatherParity.RetainHierarchyAcrossUpdates);
        Console.WriteLine("PASS: batch parity for nested transforms and all renderer kinds");
        InFreshWorld(WorldChangesInvalidateTheSharedGather);
        Console.WriteLine("PASS: transform and renderer changes invalidate the shared shadow gather");
        InFreshWorld(AChangedGatherAllocatesNothing);
        Console.WriteLine("PASS: a gather after the casters move reuses its buffer and allocates nothing");
        InFreshWorld(ShadowSourceParity.MatchOldBuild);
        Console.WriteLine("PASS: shadow sources match the old build for every renderer kind and every destroyed state");
#if DEBUG
        InFreshWorld(ShadowGatherParity.CountCrossings);
        InFreshWorld(ShadowSourceParity.CountGetComponentCalls);
        Console.WriteLine("PASS: building shadow sources makes no GetComponent call");
#endif
    }

    private static void InFreshWorld(Action test)
    {
        DisunityHost.LoadWorld();
        try
        {
            test();
            default(ScriptableRenderContext).Submit();
        }
        finally
        {
            GraphicsSettings.defaultRenderPipeline = null;
            DisunityHost.UnloadWorld();
        }
    }

    private static Camera NewCamera()
    {
        var camera = DisunityHost.CreateGameObject().AddComponent<Camera>();
        camera.fieldOfView = 60f;
        camera.nearClipPlane = 0.3f;
        camera.farClipPlane = 100f;
        camera.cullingMask = -1;
        return camera;
    }

    private static void NewSun()
    {
        var owner = DisunityHost.CreateGameObject();
        owner.transform.rotation = Quaternion.Euler(50f, -30f, 0f);
        var light = owner.AddComponent<Light>();
        light.type = LightType.Directional;
        light.shadows = LightShadows.Soft;
    }

    private static GameObject NewCube(Vector3 position)
    {
        var cube = GameObject.CreatePrimitive(PrimitiveType.Cube);
        cube.transform.position = position;
        return cube;
    }

    private static Bounds CasterBounds(Camera camera, uint mask)
    {
        Expect.That(camera.TryGetCullingParameters(out var parameters), "the camera can be culled");
        parameters.cullingMask = mask;
        var context = default(ScriptableRenderContext);
        var results = context.Cull(ref parameters);
        Expect.That(results.GetShadowCasterBounds(0, out var bounds), "the sun has casters");
        return bounds;
    }

    // Old World's casters move every frame, and each new gather copied every caster record into a new array
    // (about 1,400 samples, 2.3% of the main thread in RomeTurn42, gpujob 001548). Readers use the records only
    // while they ask, so the gather can hand out its own buffer.
    private static void AChangedGatherAllocatesNothing()
    {
        NewCamera();
        NewSun();
        var cubes = new GameObject[200];
        for (var i = 0; i < cubes.Length; i++) cubes[i] = NewCube(new Vector3(i % 20, 0f, 10f + i / 20));
        var count = 0;
        for (var frame = 0; frame < 3; frame++)
        {
            cubes[0].transform.position = new Vector3(0f, frame, 10f);
            DisunityHost.Step(0.016f);
            count = ShadowCasterCache.Get().Length;
        }
        Expect.Equal(cubes.Length, count, "every cube is a caster");
        cubes[0].transform.position = new Vector3(0f, 9f, 10f);
        DisunityHost.Step(0.016f);
        var gathers = ShadowCasterCache.Gathers;
        var before = GC.GetAllocatedBytesForCurrentThread();
        var casters = ShadowCasterCache.Get();
        var allocated = GC.GetAllocatedBytesForCurrentThread() - before;
        Expect.Equal(gathers + 1, ShadowCasterCache.Gathers, "the moved cube made a new gather");
        Expect.Equal(cubes.Length, casters.Length, "the new gather still lists every cube");
        Expect.That(allocated < 1024, $"a gather of {casters.Length} moved casters allocated {allocated} bytes");
    }

    private static void TwoCullsInOneFrameGatherOnce()
    {
        var camera = NewCamera();
        NewSun();
        NewCube(new Vector3(0f, 0f, 10f));
        var before = ShadowCasterCache.Gathers;
        var first = CasterBounds(camera, uint.MaxValue);
        var second = CasterBounds(camera, 1u);
        Expect.Equal(1, ShadowCasterCache.Gathers - before, "gathers for two culls of one frame");
        Expect.That(first == second, $"both culls see the same casters: {first} and {second}");
    }

    private static void ARendererAddedBetweenFramesIsSeen()
    {
        var camera = NewCamera();
        NewSun();
        NewCube(new Vector3(0f, 0f, 10f));
        var near = CasterBounds(camera, uint.MaxValue);
        DisunityHost.Step(0.016f);
        NewCube(new Vector3(8f, 0f, 30f));
        DisunityHost.Step(0.016f);
        var both = CasterBounds(camera, uint.MaxValue);
        Expect.That(both.max.z > near.max.z + 10f && both.max.x > near.max.x + 5f, $"the cube added between frames is a caster: {near} then {both}");
    }

    private static void ARendererAddedInsideTheFrameIsSeen()
    {
        var camera = NewCamera();
        NewSun();
        var cube = NewCube(new Vector3(0f, 0f, 10f));
        var near = CasterBounds(camera, uint.MaxValue);
        NewCube(new Vector3(8f, 0f, 30f));
        var both = CasterBounds(camera, uint.MaxValue);
        Expect.That(both.max.z > near.max.z + 10f, $"the cube added after the first gather is a caster: {near} then {both}");
        UnityEngine.Object.DestroyImmediate(cube);
        var far = CasterBounds(camera, uint.MaxValue);
        Expect.That(far.min.z > near.min.z + 10f, $"the destroyed cube no longer is: {both} then {far}");
    }

    private static void EachRenderedFrameGathersOnceAcrossItsCulls()
    {
        NewCamera();
        NewSun();
        NewCube(new Vector3(0f, 0f, 10f));
        GraphicsSettings.defaultRenderPipeline = new CullTwiceAsset();
        var before = ShadowCasterCache.Gathers;
        DisunityHost.Step(0.016f);
        DisunityHost.RenderFrame();
        DisunityHost.RenderFrame();
        Expect.Equal(1, ShadowCasterCache.Gathers - before, "gathers for nested renders in one world frame");
    }

    private static void TerrainCellCameraChangesReuseTheGather()
    {
        var camera = NewCamera();
        NewSun();
        var cube = NewCube(new Vector3(0f, 0f, 10f));
        var unrelated = DisunityHost.CreateGameObject();
        var before = ShadowCasterCache.Gathers;
        camera.targetTexture = new RenderTexture(16, 16, 0);
        GraphicsSettings.defaultRenderPipeline = new CullTwiceAsset();
        DisunityHost.Step(0.016f);
        camera.Render();
        var firstRenderGathers = ShadowCasterCache.Gathers;

        camera.transform.localPosition = new Vector3(12f, 8f, -4f);
        camera.Render();
        Expect.Equal(firstRenderGathers, ShadowCasterCache.Gathers, "camera movement does not invalidate the caster gather");

        camera.orthographicSize = 32f;
        camera.cullingMask = 1 << 6;
        camera.gameObject.layer = 6;
        unrelated.SetActive(false);
        unrelated.layer = 4;
        camera.Render();

        Expect.Equal(1, ShadowCasterCache.Gathers - before, "gathers after terrain-cell camera changes");
        cube.layer = 9;
        Expect.Equal(9u, ShadowCasterCache.Get()[0].layer, "a caster layer change appears in the next gather");
        cube.SetActive(false);
        Expect.Equal(0, ShadowCasterCache.Get().Length, "an inactive caster disappears in the next gather");
    }

    private static void GatherPinsCasterRecordsAndOrder()
    {
        var first = NewCube(new Vector3(2f, 0f, 10f));
        var second = NewCube(new Vector3(-3f, 1f, 20f));
        second.layer = 6;
        second.GetComponent<MeshRenderer>()!.shadowCastingMode = ShadowCastingMode.TwoSided;
        var disabled = NewCube(new Vector3(0f, 0f, 30f));
        disabled.GetComponent<MeshRenderer>()!.enabled = false;
        var noShadows = NewCube(new Vector3(0f, 0f, 40f));
        noShadows.GetComponent<MeshRenderer>()!.shadowCastingMode = ShadowCastingMode.Off;
        var destroyed = NewCube(new Vector3(0f, 0f, 50f));
        UnityEngine.Object.DestroyImmediate(destroyed);

        var casters = ShadowCasterCache.Get();
        Expect.Equal(3, casters.Length, "renderers with meshes, including shadow-off modes");
        ExpectCaster(casters[0], first.GetComponent<MeshRenderer>()!, ShadowCastingMode.On, 0);
        ExpectCaster(casters[1], second.GetComponent<MeshRenderer>()!, ShadowCastingMode.TwoSided, 6);
        ExpectCaster(casters[2], noShadows.GetComponent<MeshRenderer>()!, ShadowCastingMode.Off, 0);
    }

    private static void ExpectCaster(Disunity.Native.DisunityShadowCaster caster, Renderer renderer, ShadowCastingMode mode, uint layer)
    {
        var bounds = renderer.bounds;
        Expect.That(caster.min_x == bounds.min.x && caster.min_y == bounds.min.y && caster.min_z == bounds.min.z
            && caster.max_x == bounds.max.x && caster.max_y == bounds.max.y && caster.max_z == bounds.max.z,
            $"caster bounds match {bounds}");
        Expect.That(caster.casting_mode == (uint)mode && caster.layer == layer, "caster mode and layer");
    }

    private static void WorldChangesInvalidateTheSharedGather()
    {
        var cube = NewCube(new Vector3(0f, 0f, 10f));
        var renderer = cube.GetComponent<MeshRenderer>()!;
        var initial = ShadowCasterCache.Get().ToArray();
        var gatherCount = ShadowCasterCache.Gathers;
        Expect.That(initial.AsSpan().SequenceEqual(ShadowCasterCache.Get()), "an unchanged world reuses the gathered casters");
        Expect.Equal(gatherCount, ShadowCasterCache.Gathers, "repeated gather count");

        cube.transform.position = new Vector3(4f, 0f, 10f);
        var moved = ShadowCasterCache.Get();
        Expect.That(moved[0].min_x > initial[0].min_x + 3f, "a moved transform appears in the next gather");
        renderer.enabled = false;
        Expect.Equal(0, ShadowCasterCache.Get().Length, "a disabled renderer disappears from the next gather");
    }
}
