using Disunity.Hosting;
using Unity.Collections;
using UnityEngine;
using UnityEngine.Rendering;

/// <summary>Renderer lists: a culling result becomes a drawing list or a shadow caster list in the world, and a command buffer draws
/// the list. The tests read the offscreen work back the way a host takes it.</summary>
internal static class RendererListTests
{
    [ManagedTest("RendererListTests.Run", Library = LibraryUse.Before, TypedGraphics = true, InFullRun = true, Order = 241)]
    public static void Run()
    {
        DisunityHost.LoadWorld();
        try
        {
            DrawListCarriesItsSettings();
            Console.WriteLine("PASS: CreateRendererList sends the culling result first, then a list with the pass names, queue range, masks, sorting, per-object data and override material");
            ShadowListCarriesItsSplit();
            Console.WriteLine("PASS: CreateShadowRendererList sends the light index, split planes and sphere, objects filter, projection and layer test");
            ShadowListsUseMasksCapturedAtCull();
            Console.WriteLine("PASS: shadow lists use each visible light's rendering layer mask captured at Cull");
            CullShadowCastersInfosSelectTheDefaultListSplit();
            Console.WriteLine("PASS: a list without split data takes its light's next split from the copied infos, and a later CullShadowCasters restarts the positions");
            ShadowInfoRangesCountPerLight();
            Console.WriteLine("PASS: each light counts its own shadow lists through its own split range");
            PipelineSplitDataWinsOverInfos();
            Console.WriteLine("PASS: split data a pipeline puts in ShadowDrawingSettings wins over the CullShadowCasters infos");
            ShadowInfosRejectOutOfBoundsRanges();
            Console.WriteLine("PASS: a split range outside the split buffer throws ArgumentException and leaves the earlier infos in place");
            ListsAreDistinctAndEqualById();
            Console.WriteLine("PASS: each list has its own id, a valid list is not the null list, and lists compare by id");
            DrawRecordsInOrder();
            Console.WriteLine("PASS: CommandBuffer.DrawRendererList records the draw in order with the other commands, sent when the context submits");
            InvalidListsAreRefused();
            Console.WriteLine("PASS: DrawRendererList of an invalid list throws ArgumentException and records nothing");
            BadSettingsAreRefused();
            Console.WriteLine("PASS: a list without a culling result, pass name or valid queue range, or with a destroyed override material, throws ArgumentException");
            StatusFollowsValidity();
            Console.WriteLine("PASS: QueryRendererListStatus reports invalid for the null list and populated for a list; PrepareRendererListsAsync does nothing");
            UiOverlayListsRecordOverlayWork();
            Console.WriteLine("PASS: an overlay list with UIToolkit_UGUI records a UI overlay item between the surrounding global writes, and LowLevel records nothing");
            SkyboxListsUseCameraAndMatrices();
            Console.WriteLine("PASS: skybox renderer lists retain their camera and matrices and draw in command order");
            DestroyedSkyMaterialsFailForBothEntryPoints();
            Console.WriteLine("PASS: sky materials destroyed between recording and Submit fail with a caller-neutral message");
            DrawSkyboxRecordsAtTheCallSite();
            Console.WriteLine("PASS: DrawSkybox selects the enabled camera sky or scene sky at the call and submits it between executed buffers");
            ListsEndWithTheirFrame();
            Console.WriteLine("PASS: a list cannot be drawn after the frame that made it, and a stale list is refused when the draw is sent");
            ParamsValidityFollowsTheCullingResult();
            Console.WriteLine("PASS: RendererListParams.isValid is true once its culling results hold a culling result");
        }
        finally
        {
            ScriptableRenderContext.DiscardPending();
            DisunityHost.UnloadWorld();
        }
    }

    private static void Same(string[] expected, string[] actual, string what) =>
        Expect.That(expected.SequenceEqual(actual), $"{what}: expected\n  {string.Join("\n  ", expected)}\ngot\n  {string.Join("\n  ", actual)}");

    private static Camera NewCamera()
    {
        var camera = DisunityHost.CreateGameObject().AddComponent<Camera>();
        camera.fieldOfView = 60f;
        camera.nearClipPlane = 0.3f;
        camera.farClipPlane = 100f;
        return camera;
    }

    /// <summary>A camera's culling result, queued and not yet sent.</summary>
    private static CullingResults Cull(ScriptableRenderContext context)
    {
        GraphicsProbe.Take();
        Expect.That(NewCamera().TryGetCullingParameters(out var parameters), "the camera can be culled");
        return context.Cull(ref parameters);
    }

    private static DrawingSettings Drawing(params string[] names)
    {
        var settings = new DrawingSettings(new ShaderTagId(names[0]), new SortingSettings { criteria = SortingCriteria.CommonOpaque });
        for (var slot = 1; slot < names.Length; slot++) settings.SetShaderPassName(slot, new ShaderTagId(names[slot]));
        return settings;
    }

    private static string CullLine(string record) => record.Split(' ')[1].Substring("id=".Length);

    private static void DrawListCarriesItsSettings()
    {
        var context = default(ScriptableRenderContext);
        var culling = Cull(context);
        var material = new Material(Material.SpriteLit);
        var drawing = Drawing("UniversalForward", "SRPDefaultUnlit");
        drawing.perObjectData = PerObjectData.LightProbe | PerObjectData.Lightmaps;
        drawing.overrideMaterial = material;
        drawing.overrideMaterialPassIndex = 2;
        var filtering = new FilteringSettings(new RenderQueueRange { lowerBound = 1000, upperBound = 2450 }, 0x55, 7);
        var parameters = new RendererListParams(culling, drawing, filtering);
        var list = context.CreateRendererList(ref parameters);
        Expect.That(list.isValid && list != RendererList.nullRendererList, "the list is valid");
        var taken = GraphicsProbe.Take();
        Expect.Equal(2, taken.Length, "the culling result, then the list");
        Expect.That(taken[0].StartsWith("Cull id=", StringComparison.Ordinal), $"the culling result comes first: {taken[0]}");
        var sorting = (uint)SortingCriteria.CommonOpaque;
        Expect.Equal(
            $"CreateList id={list.Id} draw cull={CullLine(taken[0])} tags=[UniversalForward,SRPDefaultUnlit] queue=1000..2450 layers=85 renderingLayers=7 sorting={sorting} perObject=9 material={material.WorldLink.Id} pass=2",
            taken[1], "the list record");
    }

    private static void ShadowListCarriesItsSplit()
    {
        var context = default(ScriptableRenderContext);
        var light = DisunityHost.CreateGameObject().AddComponent<Light>();
        light.type = LightType.Directional;
        var culling = Cull(context);
        var lightIndex = Array.FindIndex(culling.visibleLights.ToArray(), visible => visible.light == light);
        Expect.That(lightIndex >= 0, "the directional light is visible");
        var split = new ShadowSplitData { cullingSphere = new Vector4(1f, 2f, 3f, 40f), cullingPlaneCount = 2 };
        split.SetCullingPlane(0, new Plane(new Vector3(0f, 1f, 0f), 2.5f));
        split.SetCullingPlane(1, new Plane(new Vector3(1f, 0f, 0f), -4f));
        var settings = new ShadowDrawingSettings(culling, lightIndex, BatchCullingProjectionType.Orthographic)
        {
            splitData = split,
            objectsFilter = ShadowObjectsFilter.StaticOnly,
            useRenderingLayerMaskTest = true,
        };
        var list = context.CreateShadowRendererList(ref settings);
        var taken = GraphicsProbe.Take();
        Expect.Equal(2, taken.Length, "the culling result, then the list");
        Expect.Equal(
            $"CreateList id={list.Id} shadow cull={CullLine(taken[0])} light={lightIndex} planes=[(0 1 0 2.5),(1 0 0 -4)] sphere=(1 2 3 40) filter=2 projection=2 layerTest=1 lightRenderingLayers={unchecked((uint)light.renderingLayerMask)}",
            taken[1], "the shadow list record");
        var second = Cull(context);
        var none = new ShadowDrawingSettings(second, 0);
        var bare = context.CreateShadowRendererList(ref none);
        var again = GraphicsProbe.Take();
        Expect.Equal(
            $"CreateList id={bare.Id} shadow cull={CullLine(again[0])} light=0 planes=[] sphere=(0 0 0 0) filter=0 projection=1 layerTest=0 lightRenderingLayers=0",
            again[1], "an empty split and the defaults");
        UnityEngine.Object.DestroyImmediate(light.gameObject);
    }

    private static void CullShadowCastersInfosSelectTheDefaultListSplit()
    {
        var context = default(ScriptableRenderContext);
        var culling = Cull(context);
        var first = Split(3f);
        var second = Split(4f);
        var splits = new NativeArray<ShadowSplitData>([first, second], Allocator.Temp);
        var lights = new NativeArray<LightShadowCasterCullingInfo>(
            [new LightShadowCasterCullingInfo { splitRange = new RangeInt(0, 2) }], Allocator.Temp);
        context.CullShadowCasters(culling, new ShadowCastersCullingInfos { splitBuffer = splits, perLightInfos = lights });
        splits.Dispose();
        lights.Dispose();
        var a = Shadow(context, culling, 0);
        var b = Shadow(context, culling, 0);
        var fallback = Shadow(context, culling, 0);
        var replacement = Split(5f);
        using var replacementSplits = new NativeArray<ShadowSplitData>([replacement], Allocator.Temp);
        using var replacementLights = new NativeArray<LightShadowCasterCullingInfo>(
            [new LightShadowCasterCullingInfo { splitRange = new RangeInt(0, 1) }], Allocator.Temp);
        context.CullShadowCasters(culling, new ShadowCastersCullingInfos
        {
            splitBuffer = replacementSplits,
            perLightInfos = replacementLights,
        });
        var restarted = Shadow(context, culling, 0);
        var records = GraphicsProbe.TakeOrdered();
        var cullId = CullLine(records[0]);
        Expect.That(ContainsList(records, cullId, a, 0, "(1 0 0 -3)", "(3 0 0 20)"), "the first list uses split zero copied before source disposal");
        Expect.That(ContainsList(records, cullId, b, 0, "(1 0 0 -4)", "(4 0 0 20)"), "the second list uses split one");
        Expect.That(ContainsList(records, cullId, fallback, 0, "", "(0 0 0 0)"), "a list past the split range keeps its default split");
        Expect.That(ContainsList(records, cullId, restarted, 0, "(1 0 0 -5)", "(5 0 0 20)"), "a later call replaces infos and restarts the list position");
    }

    private static void ShadowInfoRangesCountPerLight()
    {
        var context = default(ScriptableRenderContext);
        var culling = Cull(context);
        using var splits = new NativeArray<ShadowSplitData>([Split(1f), Split(2f), Split(3f), Split(4f)], Allocator.Temp);
        using var lights = new NativeArray<LightShadowCasterCullingInfo>([
            new() { splitRange = new RangeInt(0, 2) }, new() { splitRange = new RangeInt(2, 2) },
        ], Allocator.Temp);
        context.CullShadowCasters(culling, new ShadowCastersCullingInfos { splitBuffer = splits, perLightInfos = lights });
        var lightZeroFirst = Shadow(context, culling, 0);
        var lightOneFirst = Shadow(context, culling, 1);
        var lightZeroSecond = Shadow(context, culling, 0);
        var lightOneSecond = Shadow(context, culling, 1);
        var records = GraphicsProbe.TakeOrdered();
        var cullId = CullLine(records[0]);
        Expect.That(ContainsList(records, cullId, lightZeroFirst, 0, "(1 0 0 -1)", "(1 0 0 20)"), "light zero's first list uses its first split");
        Expect.That(ContainsList(records, cullId, lightOneFirst, 1, "(1 0 0 -3)", "(3 0 0 20)"), "light one's first list uses its first split after alternating lists");
        Expect.That(ContainsList(records, cullId, lightZeroSecond, 0, "(1 0 0 -2)", "(2 0 0 20)"), "light zero's second list uses its second split");
        Expect.That(ContainsList(records, cullId, lightOneSecond, 1, "(1 0 0 -4)", "(4 0 0 20)"), "light one's second list uses its second split");
    }

    private static void PipelineSplitDataWinsOverInfos()
    {
        var context = default(ScriptableRenderContext);
        var culling = Cull(context);
        using var splits = new NativeArray<ShadowSplitData>([Split(3f)], Allocator.Temp);
        using var lights = new NativeArray<LightShadowCasterCullingInfo>(
            [new LightShadowCasterCullingInfo { splitRange = new RangeInt(0, 1) }], Allocator.Temp);
        context.CullShadowCasters(culling, new ShadowCastersCullingInfos { splitBuffer = splits, perLightInfos = lights });
        var pipelineSplit = Split(8f);
        var settings = new ShadowDrawingSettings(culling, 0) { splitData = pipelineSplit };
        var list = context.CreateShadowRendererList(ref settings);
        var records = GraphicsProbe.TakeOrdered();
        var cullId = CullLine(records[0]);
        Expect.That(ContainsList(records, cullId, list, 0, "(1 0 0 -8)", "(8 0 0 20)"), "pipeline-provided split data wins over infos");
    }

    private static ShadowSplitData Split(float offset)
    {
        var split = new ShadowSplitData { cullingSphere = new Vector4(offset, 0f, 0f, 20f), cullingPlaneCount = 1 };
        split.SetCullingPlane(0, new Plane(new Vector3(1f, 0f, 0f), -offset));
        return split;
    }

    private static RendererList Shadow(ScriptableRenderContext context, CullingResults culling, int light)
    {
        var settings = new ShadowDrawingSettings(culling, light);
        return context.CreateShadowRendererList(ref settings);
    }

    private static bool ContainsList(string[] records, string cullId, RendererList list, int light, string planes, string sphere) =>
        records.Any(record => record.Contains(
            $"CreateList id={list.Id} shadow cull={cullId} light={light} planes=[{planes}] sphere={sphere}",
            StringComparison.Ordinal));

    private static void ShadowInfosRejectOutOfBoundsRanges()
    {
        var context = default(ScriptableRenderContext);
        var culling = Cull(context);
        using var splits = new NativeArray<ShadowSplitData>([Split(9f)], Allocator.Temp);
        using var valid = new NativeArray<LightShadowCasterCullingInfo>(
            [new LightShadowCasterCullingInfo { splitRange = new RangeInt(0, 1) }], Allocator.Temp);
        context.CullShadowCasters(culling, new ShadowCastersCullingInfos { splitBuffer = splits, perLightInfos = valid });
        using var invalid = new NativeArray<LightShadowCasterCullingInfo>(
            [new LightShadowCasterCullingInfo { splitRange = new RangeInt(1, 1) }], Allocator.Temp);
        var error = Expect.Catch<ArgumentException>(() => context.CullShadowCasters(culling,
            new ShadowCastersCullingInfos { splitBuffer = splits, perLightInfos = invalid }), "an info range outside the split buffer");
        Expect.Equal("ScriptableRenderContext.CullShadowCasters: light 0 split range 1+1 is outside split buffer length 1 (Parameter 'infos')",
            error.Message, "the range error names the light and range");
        var previous = Shadow(context, culling, 0);
        var records = GraphicsProbe.TakeOrdered();
        var cullId = CullLine(records[0]);
        Expect.That(ContainsList(records, cullId, previous, 0, "(1 0 0 -9)", "(9 0 0 20)"), "a rejected call leaves the earlier split info unchanged");
    }

    private static void ShadowListsUseMasksCapturedAtCull()
    {
        var context = default(ScriptableRenderContext);
        var firstLight = DisunityHost.CreateGameObject().AddComponent<Light>();
        firstLight.type = LightType.Directional;
        firstLight.renderingLayerMask = 0x2;
        var secondLight = DisunityHost.CreateGameObject().AddComponent<Light>();
        secondLight.type = LightType.Directional;
        secondLight.renderingLayerMask = 0x8;
        var culling = Cull(context);
        var visible = culling.visibleLights.ToArray();
        var firstIndex = Array.FindIndex(visible, light => light.light == firstLight);
        var secondIndex = Array.FindIndex(visible, light => light.light == secondLight);
        Expect.That(firstIndex >= 0 && secondIndex >= 0, "both directional lights are visible");
        firstLight.renderingLayerMask = 0x10;
        UnityEngine.Object.DestroyImmediate(secondLight);
        var firstSettings = new ShadowDrawingSettings(culling, firstIndex) { useRenderingLayerMaskTest = true };
        var secondSettings = new ShadowDrawingSettings(culling, secondIndex) { useRenderingLayerMaskTest = true };
        var offSettings = new ShadowDrawingSettings(culling, firstIndex);
        var pastSettings = new ShadowDrawingSettings(culling, visible.Length + 4) { useRenderingLayerMaskTest = true };
        _ = context.CreateShadowRendererList(ref firstSettings);
        _ = context.CreateShadowRendererList(ref secondSettings);
        _ = context.CreateShadowRendererList(ref offSettings);
        _ = context.CreateShadowRendererList(ref pastSettings);
        var records = GraphicsProbe.TakeOrdered().Where(line => line.Contains(" shadow ", StringComparison.Ordinal)).ToArray();
        Expect.That(records[0].Contains("layerTest=1 lightRenderingLayers=2", StringComparison.Ordinal), "the first mask is the value captured by Cull");
        Expect.That(records[1].Contains("layerTest=1 lightRenderingLayers=8", StringComparison.Ordinal), "the destroyed light's captured mask remains available");
        Expect.That(records[2].Contains("layerTest=0 lightRenderingLayers=0", StringComparison.Ordinal), "the disabled test carries no light mask");
        Expect.That(records[3].Contains("layerTest=0 lightRenderingLayers=0", StringComparison.Ordinal), "an index past visible lights disables the test");
        UnityEngine.Object.DestroyImmediate(firstLight.gameObject);
    }

    private static void ListsAreDistinctAndEqualById()
    {
        var context = default(ScriptableRenderContext);
        var culling = Cull(context);
        var parameters = new RendererListParams(culling, Drawing("A"), FilteringSettings.defaultValue);
        var shadow = new ShadowDrawingSettings(culling, 0);
        var first = context.CreateRendererList(ref parameters);
        var second = context.CreateRendererList(ref parameters);
        var third = context.CreateShadowRendererList(ref shadow);
        Expect.That(first != second && second != third && first != third, "each list has its own id");
        Expect.That(first.Equals(first) && first.Equals((object)first) && !first.Equals("x") && first.GetHashCode() == first.GetHashCode(), "equality by id");
        Expect.That(!default(RendererList).isValid && !RendererList.nullRendererList.isValid && default(RendererList) == RendererList.nullRendererList, "the null list");
        Expect.That(first.Id != culling.Handle && second.Id != culling.Handle && third.Id != culling.Handle, "list ids differ from the culling id");
    }

    private static void DrawRecordsInOrder()
    {
        var context = default(ScriptableRenderContext);
        var culling = Cull(context);
        var parameters = new RendererListParams(culling, Drawing("A"), FilteringSettings.defaultValue);
        var list = context.CreateRendererList(ref parameters);
        var buffer = new CommandBuffer();
        buffer.EnableShaderKeyword("BEFORE");
        buffer.DrawRendererList(list);
        buffer.DisableShaderKeyword("BEFORE");
        Expect.Equal(3, buffer.commandCount, "the draw is one command");
        context.ExecuteCommandBuffer(buffer);
        context.Submit();
        var taken = GraphicsProbe.TakeOrdered();
        Expect.Equal(5, taken.Length, "the culling result, the list and the three commands");
        Same(["Keyword BEFORE=True", $"DrawList list={list.Id}", "Keyword BEFORE=False"], taken[2..], "the draw sits between the keywords");
    }

    private static void InvalidListsAreRefused()
    {
        var buffer = new CommandBuffer();
        var error = Expect.Catch<ArgumentException>(() => buffer.DrawRendererList(default), "the null list");
        Expect.That(error.Message.Contains("CommandBuffer.DrawRendererList", StringComparison.Ordinal), $"the message names the member: {error.Message}");
        Expect.Equal(0, buffer.commandCount, "nothing was recorded");
        buffer.Release();
        Expect.Throws<ObjectDisposedException>(() => buffer.DrawRendererList(default), "a released buffer");
    }

    private static void BadSettingsAreRefused()
    {
        var context = default(ScriptableRenderContext);
        var culling = Cull(context);
        var valid = new RendererListParams(culling, Drawing("A"), FilteringSettings.defaultValue);
        var noCulling = valid;
        noCulling.cullingResults = default;
        var error = Expect.Catch<ArgumentException>(() => context.CreateRendererList(ref noCulling), "no culling result");
        Expect.That(error.Message.Contains("RendererListParams.cullingResults", StringComparison.Ordinal), $"the message names the member: {error.Message}");
        var noName = valid;
        noName.drawSettings = new DrawingSettings(ShaderTagId.none, default);
        Expect.Throws<ArgumentException>(() => context.CreateRendererList(ref noName), "no pass name");
        var unset = valid;
        unset.drawSettings = default;
        Expect.Throws<ArgumentException>(() => context.CreateRendererList(ref unset), "default drawing settings");
        var backwards = valid;
        backwards.filteringSettings = new FilteringSettings(new RenderQueueRange { lowerBound = 5, upperBound = 4 });
        Expect.Throws<ArgumentException>(() => context.CreateRendererList(ref backwards), "an empty queue range");
        var single = valid;
        single.filteringSettings = new FilteringSettings(new RenderQueueRange { lowerBound = 4, upperBound = 4 });
        Expect.That(context.CreateRendererList(ref single).isValid, "a one-queue range is accepted");
        var gone = new Material(Material.SpriteLit);
        var destroyed = valid;
        destroyed.drawSettings.overrideMaterial = gone;
        UnityEngine.Object.DestroyImmediate(gone);
        var wrongMaterial = Expect.Catch<ArgumentException>(() => context.CreateRendererList(ref destroyed), "a destroyed override material");
        Expect.That(wrongMaterial.Message.Contains("override material", StringComparison.Ordinal), $"the message says what is wrong: {wrongMaterial.Message}");
        var shadowNone = new ShadowDrawingSettings(default, 0);
        var shadowError = Expect.Catch<ArgumentException>(() => context.CreateShadowRendererList(ref shadowNone), "a shadow list without a culling result");
        Expect.That(shadowError.Message.Contains("ShadowDrawingSettings.cullingResults", StringComparison.Ordinal), $"the message names the member: {shadowError.Message}");
        var negative = new ShadowDrawingSettings(culling, -1);
        Expect.Throws<ArgumentOutOfRangeException>(() => context.CreateShadowRendererList(ref negative), "a negative light index");
    }

    private static void StatusFollowsValidity()
    {
        var context = default(ScriptableRenderContext);
        var culling = Cull(context);
        var parameters = new RendererListParams(culling, Drawing("A"), FilteringSettings.defaultValue);
        var list = context.CreateRendererList(ref parameters);
        Expect.Equal(RendererListStatus.kRendererListPopulated, context.QueryRendererListStatus(list), "a list is populated");
        Expect.Equal(RendererListStatus.kRendererListInvalid, context.QueryRendererListStatus(default), "the null list is invalid");
        Expect.Equal(RendererListStatus.kRendererListInvalid, context.QueryRendererListStatus(RendererList.nullRendererList), "the null list again");
        GraphicsProbe.Take();
        context.PrepareRendererListsAsync([list]);
        Expect.Equal(0, GraphicsProbe.Take().Length, "preparing records nothing");
    }

    private static void UiOverlayListsRecordOverlayWork()
    {
        var context = default(ScriptableRenderContext);
        var camera = DisunityHost.CreateGameObject().AddComponent<Camera>();
        GraphicsProbe.Take();
        var all = context.CreateUIOverlayRendererList(camera);
        var ugui = context.CreateUIOverlayRendererList(camera, UISubset.UIToolkit_UGUI);
        var low = context.CreateUIOverlayRendererList(camera, UISubset.LowLevel);
        Expect.That(all.isValid && ugui.isValid && low.isValid, "every subset list is valid");
        Expect.That(all != ugui && all != low && ugui != low, "different subsets are different lists");
        Expect.That(all == context.CreateUIOverlayRendererList(camera) && ugui == context.CreateUIOverlayRendererList(camera, UISubset.UIToolkit_UGUI), "equal subsets and cameras are equal");
        var otherCamera = DisunityHost.CreateGameObject().AddComponent<Camera>();
        Expect.That(all != context.CreateUIOverlayRendererList(otherCamera), "camera identity is part of list equality");
        Expect.Equal(RendererListStatus.kRendererListPopulated, context.QueryRendererListStatus(all), "All includes UIToolkit_UGUI");
        Expect.Equal(RendererListStatus.kRendererListPopulated, context.QueryRendererListStatus(ugui), "UIToolkit_UGUI records an overlay item");
        Expect.Equal(RendererListStatus.kRendererListEmpty, context.QueryRendererListStatus(low), "LowLevel records nothing");
        Expect.Equal(0, GraphicsProbe.Take().Length, "creation records no draw");
        using var buffer = new CommandBuffer();
        buffer.SetGlobalFloat("_UiDrawPosition", 1);
        buffer.DrawRendererList(all);
        buffer.SetGlobalFloat("_UiDrawPosition", 2);
        buffer.DrawRendererList(ugui);
        buffer.SetGlobalFloat("_UiDrawPosition", 3);
        buffer.DrawRendererList(low);
        buffer.SetViewport(new Rect(1, 2, 3, 4));
        context.ExecuteCommandBuffer(buffer);
        Expect.Equal(0, GraphicsProbe.Take().Length, "the queued buffer has not executed");
        context.Submit();
        var taken = GraphicsProbe.Take();
        Expect.That(taken.SequenceEqual(new[] {
            "SetGlobal _UiDrawPosition=float (1)", "DrawUiOverlay",
            "SetGlobal _UiDrawPosition=float (2)", "DrawUiOverlay",
            "SetGlobal _UiDrawPosition=float (3)", "Viewport rect=(1 2 3 4)",
        }), $"an All list records one overlay item between the global writes and LowLevel records nothing: {string.Join("; ", taken)}");
        Expect.Throws<ArgumentNullException>(() => context.CreateUIOverlayRendererList(null!), "a null camera");
    }

    private static void SkyboxListsUseCameraAndMatrices()
    {
        var context = default(ScriptableRenderContext);
        var camera = NewCamera();
        var scene = RenderSettings.skybox;
        try
        {
            RenderSettings.skybox = null;
            var none = context.CreateSkyboxRendererList(camera);
            Expect.That(none.isValid, "a skybox list is valid without a sky material");
            Expect.Equal(RendererListStatus.kRendererListEmpty, context.QueryRendererListStatus(none), "no sky material is empty");
            Same([], SkyWork(context, none), "a camera without a sky draws nothing");

            var (shared, own) = (new Material(Material.SpriteLit), new Material(Material.SpriteLit));
            RenderSettings.skybox = shared;
            var list = context.CreateSkyboxRendererList(camera);
            Expect.Equal(RendererListStatus.kRendererListPopulated, context.QueryRendererListStatus(list), "a sky material draws");
            Expect.That(list == context.CreateSkyboxRendererList(camera) && list != none, "the sky material is part of list equality");
            Same([$"DrawSkybox material={shared.WorldLink.Id} view=- projection=-"], SkyWork(context, list), "the scene's sky with the view set");

            var (projection, view) = (Matrix4x4.Scale(new Vector3(2, 3, 4)), Matrix4x4.Translate(new Vector3(5, 6, 7)));
            Same([$"DrawSkybox material={shared.WorldLink.Id} view=(1 0 0 0 0 1 0 0 0 0 1 0 5 6 7 1) projection=(2 0 0 0 0 3 0 0 0 0 4 0 0 0 0 1)"],
                SkyWork(context, context.CreateSkyboxRendererList(camera, projection, view)), "the sky with its own matrices");

            var sky = camera.gameObject.AddComponent<Skybox>();
            sky.material = own;
            Same([$"DrawSkybox material={own.WorldLink.Id} view=- projection=-"], SkyWork(context, context.CreateSkyboxRendererList(camera)),
                "a camera's own sky replaces the scene's");
            sky.enabled = false;
            Expect.That(context.CreateSkyboxRendererList(camera) == list, "a disabled Skybox leaves the scene's sky");
        }
        finally
        {
            RenderSettings.skybox = scene;
        }
        Expect.Throws<ArgumentNullException>(() => context.CreateSkyboxRendererList(null!), "a null camera");
    }

    private static void DestroyedSkyMaterialsFailForBothEntryPoints()
    {
        var context = default(ScriptableRenderContext);
        var camera = NewCamera();
        var scene = RenderSettings.skybox;
        try
        {
            var listedMaterial = new Material(Material.SpriteLit);
            RenderSettings.skybox = listedMaterial;
            var list = context.CreateSkyboxRendererList(camera);
            using (var buffer = new CommandBuffer())
            {
                buffer.DrawRendererList(list);
                context.ExecuteCommandBuffer(buffer);
            }
            UnityEngine.Object.DestroyImmediate(listedMaterial);
            var listError = Expect.Catch<ArgumentException>(context.Submit, "a sky list whose material was destroyed before Submit");
            Expect.Equal("the sky material was destroyed before the sky was drawn", listError.Message, "the renderer-list error is caller-neutral");

            var directMaterial = new Material(Material.SpriteLit);
            RenderSettings.skybox = directMaterial;
            context.DrawSkybox(camera);
            UnityEngine.Object.DestroyImmediate(directMaterial);
            var directError = Expect.Catch<ArgumentException>(context.Submit, "a direct sky draw whose material was destroyed before Submit");
            Expect.Equal("the sky material was destroyed before the sky was drawn", directError.Message, "the direct-draw error is caller-neutral");
        }
        finally
        {
            RenderSettings.skybox = scene;
            ScriptableRenderContext.DiscardPending();
        }
    }

    private static void DrawSkyboxRecordsAtTheCallSite()
    {
        var context = default(ScriptableRenderContext);
        var camera = NewCamera();
        var scene = RenderSettings.skybox;
        try
        {
            var shared = new Material(Material.SpriteLit);
            var own = new Material(Material.SpriteLit);
            RenderSettings.skybox = shared;
            using var before = new CommandBuffer();
            using var after = new CommandBuffer();
            before.SetGlobalFloat("_SkyOrder", 1);
            after.SetGlobalFloat("_SkyOrder", 2);
            context.ExecuteCommandBuffer(before);
            context.DrawSkybox(camera);
            var skybox = camera.gameObject.AddComponent<Skybox>();
            skybox.material = own;
            context.ExecuteCommandBuffer(after);
            Expect.Equal(0, GraphicsProbe.Take().Length, "executed buffers and sky are pending before Submit");
            context.Submit();
            Same([
                "SetGlobal _SkyOrder=float (1)",
                $"DrawSkybox material={shared.WorldLink.Id} view=- projection=-",
                "SetGlobal _SkyOrder=float (2)",
            ], GraphicsProbe.TakeOrdered(), "the scene sky stays at its call position");

            GraphicsProbe.Take();
            context.DrawSkybox(camera);
            context.Submit();
            Same([$"DrawSkybox material={own.WorldLink.Id} view=- projection=-"], GraphicsProbe.TakeOrdered(),
                "the enabled camera sky is selected at the call");

            skybox.enabled = false;
            GraphicsProbe.Take();
            context.DrawSkybox(camera);
            context.Submit();
            Same([$"DrawSkybox material={shared.WorldLink.Id} view=- projection=-"], GraphicsProbe.TakeOrdered(),
                "a disabled camera sky uses the scene sky");

            skybox.enabled = true;
            skybox.material = null;
            GraphicsProbe.Take();
            context.DrawSkybox(camera);
            context.Submit();
            Same([$"DrawSkybox material={shared.WorldLink.Id} view=- projection=-"], GraphicsProbe.TakeOrdered(),
                "a camera sky without a material falls back to the scene sky");

            RenderSettings.skybox = null;
            GraphicsProbe.Take();
            context.DrawSkybox(camera);
            Expect.Equal(0, GraphicsProbe.Take().Length, "a sky draw is pending");
            context.Submit();
            Expect.Equal(0, GraphicsProbe.Take().Length, "no material records no draw");
        }
        finally
        {
            RenderSettings.skybox = scene;
        }
        Expect.Throws<ArgumentNullException>(() => context.DrawSkybox(null!), "a null camera");
    }


    /// <summary>What a draw of the list records between two global writes, which must stay on either side of it. A viewport
    /// follows the first write because a global written twice with no record between keeps only its last value.</summary>
    private static string[] SkyWork(ScriptableRenderContext context, RendererList list)
    {
        GraphicsProbe.Take();
        using var buffer = new CommandBuffer();
        buffer.SetGlobalFloat("_SkyPosition", 1);
        buffer.SetViewport(new Rect(5, 6, 7, 8));
        buffer.DrawRendererList(list);
        buffer.SetGlobalFloat("_SkyPosition", 2);
        buffer.SetViewport(new Rect(1, 2, 3, 4));
        context.ExecuteCommandBuffer(buffer);
        context.Submit();
        var taken = GraphicsProbe.Take();
        Expect.That(taken.Length >= 4 && taken[0] == "SetGlobal _SkyPosition=float (1)" && taken[1] == "Viewport rect=(5 6 7 8)"
            && taken[^2] == "SetGlobal _SkyPosition=float (2)" && taken[^1] == "Viewport rect=(1 2 3 4)",
            $"the sky keeps its place: {string.Join("; ", taken)}");
        return taken[2..^2];
    }

    private static void ListsEndWithTheirFrame()
    {
        var context = default(ScriptableRenderContext);
        var culling = Cull(context);
        var parameters = new RendererListParams(culling, Drawing("A"), FilteringSettings.defaultValue);
        var list = context.CreateRendererList(ref parameters);
        GraphicsProbe.Take();
        var buffer = new CommandBuffer();
        buffer.DrawRendererList(list);
        context.ExecuteCommandBuffer(buffer);
        Expect.Throws<DisunityException>(context.Submit, "the world no longer holds the list");
        Expect.Equal(0, GraphicsProbe.Take().Length, "the refused draw left nothing");
        var old = new RendererListParams(culling, Drawing("A"), FilteringSettings.defaultValue);
        Expect.Throws<DisunityException>(() => context.CreateRendererList(ref old), "the culling result ended with its frame");
    }

    private static void ParamsValidityFollowsTheCullingResult()
    {
        var context = default(ScriptableRenderContext);
        var culling = Cull(context);
        Expect.That(!new RendererListParams(default, Drawing("A"), FilteringSettings.defaultValue).isValid, "no culling result");
        Expect.That(new RendererListParams(culling, Drawing("A"), FilteringSettings.defaultValue).isValid, "with a culling result");
        Expect.That(!default(RendererListParams).isValid, "the default value");
        var carried = new RendererListParams(culling, Drawing("A"), FilteringSettings.defaultValue);
        Expect.That(carried.tagName == ShaderTagId.none && !carried.isPassTagName && carried.tagValues == null && carried.stateBlocks == null, "the tag fields start empty");
        // URP's render graph reads both fields by name and type, so a non-nullable declaration is a MissingFieldException.
        Expect.Equal(typeof(NativeArray<ShaderTagId>?), typeof(RendererListParams).GetField(nameof(RendererListParams.tagValues))!.FieldType,
            "tagValues is a nullable array");
        Expect.Equal(typeof(NativeArray<RenderStateBlock>?), typeof(RendererListParams).GetField(nameof(RendererListParams.stateBlocks))!.FieldType,
            "stateBlocks is a nullable array");
        using var tags = new NativeArray<ShaderTagId>([new ShaderTagId("A")], Allocator.Temp);
        using var blocks = new NativeArray<RenderStateBlock>([new RenderStateBlock(RenderStateMask.Nothing)], Allocator.Temp);
        carried.tagValues = tags;
        carried.stateBlocks = blocks;
        Expect.That(context.CreateRendererList(ref carried).isValid, "a list with tag values and state blocks set is still made");
    }
}
