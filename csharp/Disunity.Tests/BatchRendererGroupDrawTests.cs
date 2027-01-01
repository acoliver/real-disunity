using Disunity.Hosting;
using Unity.Collections;
using Unity.Collections.LowLevel.Unsafe;
using Unity.Jobs;
using UnityEngine;
using UnityEngine.Rendering;

/// <summary>Culling invokes the game's BatchRendererGroup callback with the camera's (or the shadow split's) planes, and drawing a
/// renderer list records each draw command the callback wrote as one batch draw, with the list's pass tags, into every list whose
/// queue range and rendering layer filter accept the command's material. The tests read the offscreen work the way a host takes it.</summary>
internal static unsafe class BatchRendererGroupDrawTests
{
    private const string Metadata = "unity_ObjectToWorld=2147483744,_Color=2147484160";

    /// <summary>A culling callback written the way the game writes its own: it allocates the output arrays and writes a command for each
    /// run of visible instances it is told to emit, all in one draw range.</summary>
    private sealed class Emitter
    {
        public (uint Offset, uint Count)[] Runs = [];
        public int[] Visible = [];
        public BatchID Batch;
        public BatchMaterialID[] Materials = [];
        public BatchMeshID Mesh;
        public ushort[] SplitMasks = [];
        public BatchDrawCommandFlags Flags;
        public ShadowCastingMode Shadows = ShadowCastingMode.On;
        public uint RangeLayers = uint.MaxValue;
        public byte Layer;
        public int Calls;
        public Plane[] SeenPlanes = [];
        public readonly List<Plane[]> SeenPlaneSets = [];
        public BatchCullingViewType SeenView;
        public uint SeenLayerMask;
        public Action<BatchRendererGroup>? BeforeEmit;

        public JobHandle OnPerformCulling(BatchRendererGroup group, BatchCullingContext context, BatchCullingOutput output, IntPtr userContext)
        {
            Calls++;
            BeforeEmit?.Invoke(group);
            SeenPlanes = context.cullingPlanes.ToArray();
            SeenPlaneSets.Add(SeenPlanes);
            (SeenView, SeenLayerMask) = (context.viewType, context.cullingLayerMask);
            if (Runs.Length == 0) return default;
            var result = (BatchCullingOutputDrawCommands*)output.drawCommands.GetUnsafePtr();
            result->drawCommands = (BatchDrawCommand*)UnsafeUtility.Malloc(UnsafeUtility.SizeOf<BatchDrawCommand>() * Runs.Length, UnsafeUtility.AlignOf<long>(), Allocator.TempJob);
            result->drawRanges = (BatchDrawRange*)UnsafeUtility.Malloc(UnsafeUtility.SizeOf<BatchDrawRange>(), UnsafeUtility.AlignOf<long>(), Allocator.TempJob);
            result->visibleInstances = (int*)UnsafeUtility.Malloc(Visible.Length * 4, UnsafeUtility.AlignOf<long>(), Allocator.TempJob);
            (result->drawCommandCount, result->drawRangeCount, result->visibleInstanceCount) = (Runs.Length, 1, Visible.Length);
            for (var i = 0; i < Visible.Length; i++) result->visibleInstances[i] = Visible[i];
            for (var i = 0; i < Runs.Length; i++)
            {
                result->drawCommands[i] = new BatchDrawCommand
                {
                    visibleOffset = Runs[i].Offset, visibleCount = Runs[i].Count, batchID = Batch, materialID = Materials[i % Materials.Length],
                    meshID = Mesh, submeshIndex = 0, splitVisibilityMask = SplitMasks.Length == 0 ? (ushort)255 : SplitMasks[i],
                    flags = Flags,
                };
            }
            result->drawRanges[0] = new BatchDrawRange
            {
                drawCommandsType = BatchDrawCommandType.Direct, drawCommandsBegin = 0, drawCommandsCount = (uint)Runs.Length,
                filterSettings = new BatchFilterSettings { renderingLayerMask = RangeLayers, shadowCastingMode = Shadows, layer = Layer },
            };
            return default;
        }
    }

    /// <summary>A group with one mesh, the materials of the queues asked for and a raw buffer, as the game's instance renderer builds them.</summary>
    private sealed class Group : IDisposable
    {
        public readonly Emitter Emitter = new();
        public readonly BatchRendererGroup Brg;
        public readonly Mesh Mesh = Quad();
        public readonly Material[] Materials;
        public readonly GraphicsBuffer Buffer = new(GraphicsBuffer.Target.Raw, 64, 4);

        public Group(params int[] queues) : this(null, queues) { }

        public Group((uint Offset, uint Size)? window, params int[] queues)
        {
            Brg = new BatchRendererGroup(Emitter.OnPerformCulling, IntPtr.Zero);
            Materials = queues.Select(queue => new Material(Material.SpriteLit) { renderQueue = queue }).ToArray();
            Buffer.SetData(Enumerable.Range(0, 64).ToArray());
            var metadata = new NativeArray<MetadataValue>(2, Allocator.Temp);
            metadata[0] = new MetadataValue { NameID = Shader.PropertyToID("unity_ObjectToWorld"), Value = 0x80000060 };
            metadata[1] = new MetadataValue { NameID = Shader.PropertyToID("_Color"), Value = 0x80000200 };
            Emitter.Batch = window is { } range
                ? Brg.AddBatch(metadata, Buffer.bufferHandle, range.Offset, range.Size)
                : Brg.AddBatch(metadata, Buffer.bufferHandle);
            metadata.Dispose();
            Emitter.Mesh = Brg.RegisterMesh(Mesh);
            Emitter.Materials = Materials.Select(Brg.RegisterMaterial).ToArray();
        }

        public string Line(int material, string visible, string tags, ushort split = 255, string window = "0+256") =>
            $"DrawMeshBatch mesh={Mesh.RendererIdentity} material={Materials[material].WorldLink.Id} submesh=0 pass=-1 buffer={Buffer.WorldLink.Id} window={window} "
            + $"metadata=[{Metadata}] visible=[{visible}] tags=[{tags}] layer={Emitter.Layer} split={split} flags={(uint)Emitter.Flags}";

        public void Dispose()
        {
            Brg.Dispose();
            Buffer.Dispose();
        }
    }

    [ManagedTest("BatchRendererGroupDrawTests.Run", Library = LibraryUse.Before, TypedGraphics = true, InFullRun = true, Order = 108)]

    public static void Run()
    {
        GraphicsSnapshotFixture.LoadWorld();
        try
        {
            TwoCommandsGiveTwoBatchDrawsWithTheirVisibleIndexesAndTags();
            Console.WriteLine("PASS: a callback that emits two draw commands gives two batch draws with the visible indexes of each and the list's pass tags");
            AManagedBatchDrawUsesItsBufferRange();
            Console.WriteLine("PASS: a managed batch draw carries its interior buffer range, metadata, visible indexes and pass tags");
            TypedSnapshotKeepsMixedWorkInOrder();
            LateKeywordsReachTheNativeBatchDraw();
            Console.WriteLine("PASS: material and global keywords enabled after BRG registration reach its native draw");
            ADrawRangeLayerReachesTheNativeRecord();
            Console.WriteLine("PASS: a draw range on layer 17 records layer 17 in native offscreen work");
            ACallbackThatEmitsNothingGivesNoDraw();
            Console.WriteLine("PASS: a callback that emits nothing, and a disposed group, give no batch draw");
            TheCallbackSeesTheCamerasCullingPlanes();
            Console.WriteLine("PASS: the culling callback sees the camera's culling planes, a camera view and the culling mask");
            AShadowListGetsTheShadowCasterTags();
            Console.WriteLine("PASS: a shadow list invokes the callback with the split's planes as a light view and draws with the ShadowCaster tag, for casters only");
            ACallbackWithMaskOneCastsInCascadesZeroAndOne();
            Console.WriteLine("PASS: a callback that writes mask 1 casts in cascades 0 and 1");
            AShadowSplitWithoutAMaskStillDrawsCasters();
            Console.WriteLine("PASS: a shadow split with no mask still draws its casters");
            DefaultSplitDataStillDrawsCasters();
            Console.WriteLine("PASS: a shadow list with default split data still draws its casters");
            SplitVisibilityMasksSelectCameraAndCascadeDraws();
            Console.WriteLine("PASS: camera lists select batch commands by bit 0 and shadow lists draw every caster their culling returned");
            ShadowInfosReachEachBatchListCull();
            Console.WriteLine("PASS: each shadow batch callback receives its light's next split and draws only its own callback result");
            EachListTakesTheDrawsItsFilterAccepts();
            Console.WriteLine("PASS: each renderer list of a camera takes the batch draws whose material is in its queue range and whose range shares a rendering layer");
            ShadowListsFilterBatchRenderingLayers();
            Console.WriteLine("PASS: shadow lists filter batch ranges by the captured light rendering layer mask");
            ASetCanReleaseAfterRemovingItsBatchTwice();
            Console.WriteLine("PASS: a callback can release an empty set after removing its batch twice while another set keeps drawing");
            ACallbackMayRemoveTheEmptyBatchBeforeEmitting();
            Console.WriteLine("PASS: a callback that removes the empty batch ID and then emits draw commands has its draws recorded");
            AThrowingCallbackLeavesOutOnlyThatCull();
            Console.WriteLine("PASS: a callback that throws gives no draws for that cull and is asked again at the next one");
            ARepeatBatchDrawAllocatesNothingForItsNames();
            Console.WriteLine("PASS: recording a batch draw again reuses its metadata names and pass tags");
        }
        finally
        {
            ScriptableRenderContext.DiscardPending();
            GraphicsSnapshotFixture.UnloadWorld();
        }
    }

    private static Mesh Quad()
    {
        var mesh = new Mesh { vertices = [new Vector3(0, 0, 0), new Vector3(1, 0, 0), new Vector3(0, 1, 0), new Vector3(1, 1, 0)] };
        mesh.SetTriangles(new[] { 0, 1, 2, 1, 3, 2 }, 0);
        return mesh;
    }

    private static ScriptableCullingParameters CameraParameters()
    {
        var camera = DisunityHost.CreateGameObject().AddComponent<Camera>();
        camera.farClipPlane = 100f;
        Expect.That(camera.TryGetCullingParameters(out var parameters), "the camera can be culled");
        return parameters;
    }

    private static DrawingSettings Drawing(params string[] names)
    {
        var settings = new DrawingSettings(new ShaderTagId(names[0]), new SortingSettings { criteria = SortingCriteria.CommonOpaque });
        for (var slot = 1; slot < names.Length; slot++) settings.SetShaderPassName(slot, new ShaderTagId(names[slot]));
        return settings;
    }

    /// <summary>Executes a buffer that draws the lists and returns the records after the culling and the list creations.</summary>
    private static string[] DrawAll(ScriptableRenderContext context, params RendererList[] lists)
    {
        var buffer = new CommandBuffer();
        foreach (var list in lists) buffer.DrawRendererList(list);
        context.ExecuteCommandBuffer(buffer);
        context.Submit();
        return GraphicsProbe.TakeOrdered().Where(line => line.StartsWith("DrawMeshBatch", StringComparison.Ordinal)).ToArray();
    }

    private static RendererList DrawList(ScriptableRenderContext context, CullingResults culling, FilteringSettings filtering, params string[] tags)
    {
        var parameters = new RendererListParams(culling, Drawing(tags), filtering);
        return context.CreateRendererList(ref parameters);
    }

    // Old World records hundreds of batch draws per update. Each one rebuilt the metadata name list, joined it and the pass
    // tags into strings and encoded both (about 60 samples of the game phase in RomeTurn42, gpujob 001548). A batch's metadata
    // and a list's tags do not change, so a repeat draw sends the bytes it sent before.
    private static void ARepeatBatchDrawAllocatesNothingForItsNames()
    {
        using var group = new Group(2000);
        var batch = group.Brg.GetBatch(group.Emitter.Batch)!;
        var draw = new BatchDraw(group.Mesh, group.Materials[0], 0, batch, [0, 1], new BatchFilterSettings { layer = 0 }, 1, 0);
        string[] tags = ["UniversalForward", "SRPDefaultUnlit"];
        GraphicsProbe.Take();
        WorldGraphics.RecordDrawBatch(draw, tags, 0);
        var before = GC.GetAllocatedBytesForCurrentThread();
        WorldGraphics.RecordDrawBatch(draw, tags, 0);
        var allocated = GC.GetAllocatedBytesForCurrentThread() - before;
        var drawn = GraphicsProbe.TakeOrdered().Where(line => line.StartsWith("DrawMeshBatch", StringComparison.Ordinal)).ToArray();
        Expect.Equal(2, drawn.Length, "both draws were recorded");
        Expect.Equal(drawn[0], drawn[1], "the repeat draw records the same names, words and tags");
        Expect.That(allocated == 0, $"a repeat batch draw allocated {allocated} bytes");
    }

    private static void TwoCommandsGiveTwoBatchDrawsWithTheirVisibleIndexesAndTags()
    {
        using var group = new Group(2000);
        group.Emitter.Runs = [(0, 3), (3, 1)];
        group.Emitter.Visible = [5, 1, 2, 7];
        GraphicsProbe.Take();
        var context = default(ScriptableRenderContext);
        var parameters = CameraParameters();
        var culling = context.Cull(ref parameters);
        var list = DrawList(context, culling, FilteringSettings.defaultValue, "UniversalForward", "SRPDefaultUnlit");
        var drawn = DrawAll(context, list);
        Expect.Sequence(
            new[] { group.Line(0, "5,1,2", "UniversalForward,SRPDefaultUnlit"), group.Line(0, "7", "UniversalForward,SRPDefaultUnlit") }, drawn,
            "one batch draw for each command, in the callback's order");
        Expect.Equal(1, group.Emitter.Calls, "the callback ran once, for the cull");
    }

    private static void AManagedBatchDrawUsesItsBufferRange()
    {
        using var group = new Group((32, 128), 2000);
        group.Emitter.Runs = [(0, 3)];
        group.Emitter.Visible = [5, 1, 2];
        GraphicsProbe.Take();
        var context = default(ScriptableRenderContext);
        var parameters = CameraParameters();
        var culling = context.Cull(ref parameters);
        var list = DrawList(context, culling, FilteringSettings.defaultValue, "UniversalForward", "SRPDefaultUnlit");
        Expect.Sequence(
            new[] { group.Line(0, "5,1,2", "UniversalForward,SRPDefaultUnlit", window: "32+128") },
            DrawAll(context, list),
            "the native draw records the batch's interior buffer range and emitted instance data");
    }

    private static void TypedSnapshotKeepsMixedWorkInOrder()
    {
        using var group = new Group(2000);
        group.Emitter.Runs = [(0, 1)];
        group.Emitter.Visible = [7];
        group.Emitter.Layer = 7;
        group.Emitter.SplitMasks = [3];
        group.Emitter.Flags = BatchDrawCommandFlags.HasMotion;
        using var buffer = new CommandBuffer();
        buffer.DrawProcedural(Matrix4x4.identity, group.Materials[0], 0, MeshTopology.Triangles, 3, 4);
        Graphics.ExecuteCommandBuffer(buffer);
        buffer.Clear();

        var context = default(ScriptableRenderContext);
        var parameters = CameraParameters();
        var culling = context.Cull(ref parameters);
        var list = DrawList(context, culling, FilteringSettings.defaultValue, "UniversalForward", "SRPDefaultUnlit");
        buffer.DrawRendererList(list);
        buffer.EnableShaderKeyword("TYPED_BATCH_MARKER");
        buffer.DrawRendererList(list);
        context.ExecuteCommandBuffer(buffer);
        context.Submit();

        GraphicsSnapshotFixture.Capture();
        GraphicsSnapshotFixture.Check("interleaved-work", group.Mesh.RendererIdentity, group.Buffer.WorldLink.Id);
        GraphicsSnapshotFixture.Capture();
        GraphicsSnapshotFixture.Check("drained-work");
        Shader.DisableKeyword("TYPED_BATCH_MARKER");
    }

    private static void LateKeywordsReachTheNativeBatchDraw()
    {
        const string local = "BRG_VERTEX_COLOUR";
        const string global = "BRG_QUALITY_LOW";
        using var group = new Group(2000);
        group.Emitter.Runs = [(0, 1)];
        group.Emitter.Visible = [0];
        var material = group.Materials[0];
        var materialId = material.WorldLink.Id;
        GraphicsProbe.Take();
        var context = default(ScriptableRenderContext);
        var parameters = CameraParameters();
        var culling = context.Cull(ref parameters);
        var list = DrawList(context, culling, FilteringSettings.defaultValue, "UniversalForward");
        material.EnableKeyword(local);
        Shader.EnableKeyword(global);
        try
        {
            var buffer = new CommandBuffer();
            buffer.DrawRendererList(list);
            context.ExecuteCommandBuffer(buffer);
            context.Submit();
            buffer.Release();
            var work = GraphicsProbe.TakeOrdered();
            var draw = Array.IndexOf(work, group.Line(0, "0", "UniversalForward"));
            Expect.That(draw >= 0, "BRG draws the registered material by its live native handle");
            Expect.That(WorldGraphicsTests.KeywordOn(WorldGraphics.ScopeMaterial, materialId, local), "late material keyword is enabled on the draw's native material");
            var enable = Array.IndexOf(work, $"Keyword {global}=True");
            Expect.That(enable >= 0 && enable < draw, "Shader.EnableKeyword precedes the native BRG draw");
        }
        finally
        {
            Shader.DisableKeyword(global);
        }
    }

    private static void ADrawRangeLayerReachesTheNativeRecord()
    {
        using var group = new Group(2000);
        group.Emitter.Runs = [(0, 1)];
        group.Emitter.Visible = [5];
        group.Emitter.Layer = 17;
        GraphicsProbe.Take();
        var context = default(ScriptableRenderContext);
        var parameters = CameraParameters();
        var culling = context.Cull(ref parameters);
        var list = DrawList(context, culling, FilteringSettings.defaultValue, "UniversalForward");
        var record = DrawAll(context, list).Single();
        Expect.That(record.Contains(" layer=17 ", StringComparison.Ordinal), $"the native batch must carry layer 17: {record}");
    }

    private static void ACallbackThatEmitsNothingGivesNoDraw()
    {
        var group = new Group(2000);
        GraphicsProbe.Take();
        var context = default(ScriptableRenderContext);
        var parameters = CameraParameters();
        var culling = context.Cull(ref parameters);
        Expect.Sequence(Array.Empty<string>(), DrawAll(context, DrawList(context, culling, FilteringSettings.defaultValue, "A")), "an empty output draws nothing");
        Expect.Equal(1, group.Emitter.Calls, "the callback ran");
        group.Emitter.Runs = [(0, 1)];
        group.Emitter.Visible = [1];
        group.Dispose();
        var second = context.Cull(ref parameters);
        Expect.Sequence(Array.Empty<string>(), DrawAll(context, DrawList(context, second, FilteringSettings.defaultValue, "A")), "a disposed group is not asked");
        Expect.Equal(1, group.Emitter.Calls, "the callback of a disposed group did not run again");
    }

    private static void TheCallbackSeesTheCamerasCullingPlanes()
    {
        using var group = new Group(2000);
        var context = default(ScriptableRenderContext);
        var parameters = CameraParameters();
        parameters.cullingMask = 0x35;
        _ = context.Cull(ref parameters);
        Expect.That(parameters.cullingPlaneCount >= 6, "the camera has culling planes");
        Expect.Equal(parameters.cullingPlaneCount, group.Emitter.SeenPlanes.Length, "the callback sees every plane");
        for (var index = 0; index < parameters.cullingPlaneCount; index++)
            Expect.That(group.Emitter.SeenPlanes[index] == parameters.GetCullingPlane(index), $"culling plane {index} is the camera's");
        Expect.That(group.Emitter.SeenView == BatchCullingViewType.Camera && group.Emitter.SeenLayerMask == 0x35, "a camera view with the culling mask");
        ScriptableRenderContext.DiscardPending();
    }

    private static void AShadowListGetsTheShadowCasterTags()
    {
        using var group = new Group(2000);
        group.Emitter.Runs = [(0, 2)];
        group.Emitter.Visible = [4, 6];
        GraphicsProbe.Take();
        var context = default(ScriptableRenderContext);
        var parameters = CameraParameters();
        var culling = context.Cull(ref parameters);
        var split = new ShadowSplitData { cullingSphere = new Vector4(1f, 2f, 3f, 40f), cullingPlaneCount = 2 };
        split.SetCullingPlane(0, new Plane(new Vector3(0f, 1f, 0f), 2.5f));
        split.SetCullingPlane(1, new Plane(new Vector3(1f, 0f, 0f), -4f));
        var settings = new ShadowDrawingSettings(culling, 0) { splitData = split };
        var shadow = context.CreateShadowRendererList(ref settings);
        Expect.Equal(2, group.Emitter.SeenPlanes.Length, "the callback sees the split's planes");
        Expect.That(group.Emitter.SeenPlanes[0] == split.GetCullingPlane(0) && group.Emitter.SeenPlanes[1] == split.GetCullingPlane(1), "they are the split's planes");
        Expect.Equal(BatchCullingViewType.Light, group.Emitter.SeenView, "a light view");
        Expect.Sequence(new[] { group.Line(0, "4,6", "ShadowCaster") }, DrawAll(context, shadow), "the shadow list draws with the shadow caster tag");

        group.Emitter.Shadows = ShadowCastingMode.Off;
        var second = context.Cull(ref parameters);
        settings.cullingResults = second;
        var noCasters = context.CreateShadowRendererList(ref settings);
        var main = DrawList(context, second, FilteringSettings.defaultValue, "UniversalForward");
        Expect.Sequence(new[] { group.Line(0, "4,6", "UniversalForward") }, DrawAll(context, noCasters, main), "a range that casts no shadow is left out of the shadow list only");

        group.Emitter.Shadows = ShadowCastingMode.ShadowsOnly;
        var third = context.Cull(ref parameters);
        settings.cullingResults = third;
        var shadowsOnly = context.CreateShadowRendererList(ref settings);
        var noColor = DrawList(context, third, FilteringSettings.defaultValue, "UniversalForward");
        Expect.Sequence(new[] { group.Line(0, "4,6", "ShadowCaster") }, DrawAll(context, shadowsOnly, noColor),
            "ShadowsOnly batch ranges draw in shadow lists and never in camera colour lists");
    }

    private static void ACallbackWithMaskOneCastsInCascadesZeroAndOne()
    {
        using var group = new Group(2000);
        group.Emitter.Runs = [(0, 1)];
        group.Emitter.Visible = [20];
        group.Emitter.SplitMasks = [1];
        var context = default(ScriptableRenderContext);
        var parameters = CameraParameters();
        var firstCull = context.Cull(ref parameters);
        var cascadeZero = ShadowList(context, firstCull);
        Expect.Sequence(new[] { group.Line(0, "20", "ShadowCaster", 1) }, DrawAll(context, cascadeZero),
            "mask 1 casts in cascade 0");
        var secondCull = context.Cull(ref parameters);
        var cascadeOne = ShadowList(context, secondCull);
        Expect.Sequence(new[] { group.Line(0, "20", "ShadowCaster", 1) }, DrawAll(context, cascadeOne),
            "mask 1 also casts in cascade 1 after its culling callback");
    }

    private static void AShadowSplitWithoutAMaskStillDrawsCasters()
    {
        using var group = new Group(2000);
        group.Emitter.Runs = [(0, 1)];
        group.Emitter.Visible = [20];
        var context = default(ScriptableRenderContext);
        var parameters = CameraParameters();
        var culling = context.Cull(ref parameters);
        var split = new ShadowSplitData { cullingSphere = new Vector4(1f, 2f, 3f, 40f), cullingPlaneCount = 1 };
        split.SetCullingPlane(0, new Plane(new Vector3(0f, 1f, 0f), 2.5f));
        var settings = new ShadowDrawingSettings(culling, 0) { splitData = split };
        var shadow = context.CreateShadowRendererList(ref settings);
        Expect.Sequence(new[] { group.Line(0, "20", "ShadowCaster") }, DrawAll(context, shadow),
            "a split built without a visibility mask draws the casters returned for its planes");
    }

    private static void DefaultSplitDataStillDrawsCasters()
    {
        using var group = new Group(2000);
        group.Emitter.Runs = [(0, 1)];
        group.Emitter.Visible = [20];
        var context = default(ScriptableRenderContext);
        var parameters = CameraParameters();
        var culling = context.Cull(ref parameters);
        var settings = new ShadowDrawingSettings(culling, 0);
        var shadow = context.CreateShadowRendererList(ref settings);
        Expect.Equal(0, group.Emitter.SeenPlanes.Length, "default split data gives the callback no planes");
        Expect.Equal(BatchCullingViewType.Light, group.Emitter.SeenView, "default split data still culls for a light");
        Expect.Sequence(new[] { group.Line(0, "20", "ShadowCaster") }, DrawAll(context, shadow),
            "a shadow list with default split data draws its casters");
    }

    private static void EachListTakesTheDrawsItsFilterAccepts()
    {
        using var group = new Group(2000, 3000);
        group.Emitter.Runs = [(0, 1), (1, 2)];
        group.Emitter.Visible = [8, 9, 10];
        group.Emitter.RangeLayers = 0x3;
        GraphicsProbe.Take();
        var context = default(ScriptableRenderContext);
        var parameters = CameraParameters();
        var culling = context.Cull(ref parameters);
        var opaque = DrawList(context, culling, new FilteringSettings(new RenderQueueRange { lowerBound = 1000, upperBound = 2500 }), "Opaque");
        var transparent = DrawList(context, culling, new FilteringSettings(new RenderQueueRange { lowerBound = 2501, upperBound = 5000 }), "Transparent");
        var otherLayer = DrawList(context, culling, new FilteringSettings(RenderQueueRange.all, -1, 0x4), "Layered");
        var sharedLayer = DrawList(context, culling, new FilteringSettings(RenderQueueRange.all, -1, 0x2), "Shared");
        Expect.Sequence(new[] { group.Line(0, "8", "Opaque"), group.Line(1, "9,10", "Transparent"), group.Line(0, "8", "Shared"), group.Line(1, "9,10", "Shared") },
            DrawAll(context, opaque, transparent, otherLayer, sharedLayer), "the queue range and the rendering layer choose the draws of each list");
        Expect.Equal(1, group.Emitter.Calls, "the camera's lists share the one culling callback run");
    }

    private static void ASetCanReleaseAfterRemovingItsBatchTwice()
    {
        using var group = new Group(2000);
        using var releasedBuffer = new GraphicsBuffer(GraphicsBuffer.Target.Raw, 4, 4);
        var releasedMesh = new Mesh();
        var releasedMaterial = new Material(Material.SpriteLit);
        var mesh = group.Brg.RegisterMesh(releasedMesh);
        var material = group.Brg.RegisterMaterial(releasedMaterial);
        using var metadata = new NativeArray<MetadataValue>(0, Allocator.Temp);
        var emptyBatch = group.Brg.AddBatch(metadata, releasedBuffer.bufferHandle);
        var dropped = false;
        group.Emitter.Runs = [(0, 1)];
        group.Emitter.Visible = [8];
        group.Emitter.BeforeEmit = brg =>
        {
            if (dropped) return;
            brg.RemoveBatch(emptyBatch);
            brg.RemoveBatch(emptyBatch);
            brg.UnregisterMesh(mesh);
            brg.UnregisterMaterial(material);
            releasedBuffer.Release();
            dropped = true;
        };
        var failures = new List<string>();
        Application.LogCallback onLog = (condition, _, _) =>
        {
            if (condition.Contains("BatchRendererGroup: the culling callback threw", StringComparison.Ordinal)) failures.Add(condition);
        };
        Application.logMessageReceived += onLog;
        try
        {
            GraphicsProbe.Take();
            var context = default(ScriptableRenderContext);
            var parameters = CameraParameters();
            var expected = new[] { group.Line(0, "8", "UniversalForward") };
            var first = context.Cull(ref parameters);
            Expect.Sequence(expected, DrawAll(context, DrawList(context, first, FilteringSettings.defaultValue, "UniversalForward")),
                "the remaining set draws on the pass that releases the empty set");
            var second = context.Cull(ref parameters);
            Expect.Sequence(expected, DrawAll(context, DrawList(context, second, FilteringSettings.defaultValue, "UniversalForward")),
                "the remaining set draws on the next pass after the empty set was dropped");
        }
        finally
        {
            Application.logMessageReceived -= onLog;
        }
        Expect.That(failures.Count == 0, $"the callback completed without batch failures: {string.Join(" | ", failures)}");
        Expect.That(dropped && group.Emitter.Calls == 2, "the empty set was dropped once and both culling passes completed");
    }


    private static void ShadowListsFilterBatchRenderingLayers()
    {
        using var disjoint = new Group(2000);
        using var shared = new Group(2000);
        disjoint.Emitter.Runs = [(0, 1)];
        disjoint.Emitter.Visible = [4];
        disjoint.Emitter.RangeLayers = 0b01;
        shared.Emitter.Runs = [(0, 1)];
        shared.Emitter.Visible = [5];
        shared.Emitter.RangeLayers = 0b10;
        var light = DisunityHost.CreateGameObject().AddComponent<Light>();
        light.type = LightType.Directional;
        light.renderingLayerMask = 0b10;
        GraphicsProbe.Take();
        Expect.Sequence(new[] { shared.Line(0, "5", "ShadowCaster") }, DrawShadows(light, true), "only a range with a shared bit draws");
        Expect.Sequence(new[] { disjoint.Line(0, "4", "ShadowCaster"), shared.Line(0, "5", "ShadowCaster") }, DrawShadows(light, false),
            "the disabled test keeps both ranges");
        UnityEngine.Object.DestroyImmediate(light.gameObject);
    }

    /// <summary>Culls for itself, because reading the records ends the frame that holds the culling result.</summary>
    private static string[] DrawShadows(Light light, bool layerTest)
    {
        var context = default(ScriptableRenderContext);
        var parameters = CameraParameters();
        var culling = context.Cull(ref parameters);
        var lightIndex = Array.FindIndex(culling.visibleLights.ToArray(), visible => visible.light == light);
        Expect.That(lightIndex >= 0, "the directional light is visible");
        var settings = new ShadowDrawingSettings(culling, lightIndex)
        {
            splitData = new ShadowSplitData { cullingSphere = new Vector4(0f, 0f, 0f, 40f) },
            useRenderingLayerMaskTest = layerTest,
        };
        return DrawAll(context, context.CreateShadowRendererList(ref settings));
    }

    private static void ACallbackMayRemoveTheEmptyBatchBeforeEmitting()
    {
        using var group = new Group(2000);
        group.Emitter.Runs = [(0, 2)];
        group.Emitter.Visible = [4, 6];
        group.Emitter.BeforeEmit = brg => brg.RemoveBatch(default);
        GraphicsProbe.Take();
        var context = default(ScriptableRenderContext);
        var parameters = CameraParameters();
        var culling = context.Cull(ref parameters);
        var drawn = DrawAll(context, DrawList(context, culling, FilteringSettings.defaultValue, "UniversalForward"));
        Expect.Sequence(new[] { group.Line(0, "4,6", "UniversalForward") }, drawn, "the draws written after RemoveBatch of the empty batch ID are recorded");
    }

    private static void SplitVisibilityMasksSelectCameraAndCascadeDraws()
    {
        using var group = new Group(2000);
        group.Emitter.Runs = [(0, 1), (1, 1)];
        group.Emitter.Visible = [20, 21];
        group.Emitter.SplitMasks = [0b10, 0b01];
        group.Emitter.Flags = BatchDrawCommandFlags.HasMotion;
        GraphicsProbe.Take();
        var context = default(ScriptableRenderContext);
        var parameters = CameraParameters();
        var culling = context.Cull(ref parameters);
        var camera = DrawList(context, culling, FilteringSettings.defaultValue, "UniversalForward");
        var first = ShadowList(context, culling);
        var second = ShadowList(context, culling);
        Expect.Sequence(new[]
        {
            group.Line(0, "21", "UniversalForward", 1),
            group.Line(0, "20", "ShadowCaster", 2),
            group.Line(0, "21", "ShadowCaster", 1),
            group.Line(0, "20", "ShadowCaster", 2),
            group.Line(0, "21", "ShadowCaster", 1),
        }, DrawAll(context, camera, first, second),
            "the camera uses bit 0 and each shadow list draws every caster its culling returned");
    }

    private static void ShadowInfosReachEachBatchListCull()
    {
        using var group = new Group(2000);
        group.Emitter.BeforeEmit = _ =>
        {
            var instance = group.Emitter.Calls == 2 ? 20 : 21;
            group.Emitter.Runs = [(0, 1)];
            group.Emitter.Visible = [instance];
        };
        var context = default(ScriptableRenderContext);
        var parameters = CameraParameters();
        var culling = context.Cull(ref parameters);
        using var splits = new NativeArray<ShadowSplitData>([SplitForBatch(1f), SplitForBatch(2f)], Allocator.Temp);
        using var lights = new NativeArray<LightShadowCasterCullingInfo>(
            [new LightShadowCasterCullingInfo { splitRange = new RangeInt(0, 2) }], Allocator.Temp);
        context.CullShadowCasters(culling, new ShadowCastersCullingInfos { splitBuffer = splits, perLightInfos = lights });
        group.Emitter.SeenPlaneSets.Clear();
        var settings = new ShadowDrawingSettings(culling, 0);
        var first = context.CreateShadowRendererList(ref settings);
        var second = context.CreateShadowRendererList(ref settings);
        Expect.That(group.Emitter.SeenPlaneSets[0].SequenceEqual(new[] { splits[0].GetCullingPlane(0) })
            && group.Emitter.SeenPlaneSets[1].SequenceEqual(new[] { splits[1].GetCullingPlane(0) }),
            "the two batch callbacks see the planes of their corresponding split, got plane counts "
            + string.Join(",", group.Emitter.SeenPlaneSets.Select(planes => planes.Length)));
        Expect.Sequence(new[] { group.Line(0, "20", "ShadowCaster"), group.Line(0, "21", "ShadowCaster") }, DrawAll(context, first, second),
            "each shadow list draws only the caster returned by its own callback, in list order");
    }

    private static ShadowSplitData SplitForBatch(float offset)
    {
        var split = new ShadowSplitData { cullingSphere = new Vector4(offset, 0f, 0f, 20f), cullingPlaneCount = 1 };
        split.SetCullingPlane(0, new Plane(new Vector3(1f, 0f, 0f), -offset));
        return split;
    }

    private static RendererList ShadowList(ScriptableRenderContext context, CullingResults culling)
    {
        var split = new ShadowSplitData { cullingSphere = new Vector4(1f, 2f, 3f, 40f), cullingPlaneCount = 1 };
        split.SetCullingPlane(0, new Plane(new Vector3(0f, 1f, 0f), 2.5f));
        var settings = new ShadowDrawingSettings(culling, 0) { splitData = split };
        return context.CreateShadowRendererList(ref settings);
    }

    private static void AThrowingCallbackLeavesOutOnlyThatCull()
    {
        using var group = new Group(2000);
        group.Emitter.Runs = [(0, 1)];
        group.Emitter.Visible = [3];
        group.Emitter.BeforeEmit = _ =>
        {
            if (group.Emitter.Calls == 1) throw new InvalidOperationException("first call fails");
        };
        GraphicsProbe.Take();
        var context = default(ScriptableRenderContext);
        var parameters = CameraParameters();
        var first = context.Cull(ref parameters);
        Expect.Sequence(Array.Empty<string>(), DrawAll(context, DrawList(context, first, FilteringSettings.defaultValue, "A")), "the cull whose callback threw draws nothing");
        var second = context.Cull(ref parameters);
        Expect.Sequence(new[] { group.Line(0, "3", "A") }, DrawAll(context, DrawList(context, second, FilteringSettings.defaultValue, "A")), "the next cull draws what the callback wrote");
        Expect.Equal(2, group.Emitter.Calls, "the group was asked again");
    }
}
