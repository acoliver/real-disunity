using Disunity.Hosting;
using Unity.Collections;
using Unity.Collections.LowLevel.Unsafe;
using Unity.Jobs;
using UnityEngine;
using UnityEngine.Rendering;

/// <summary>
/// <see cref="BatchCull.Run"/> asks every live group's culling callback once, with the view, planes, layer mask and user context
/// it was given, and returns the draws the groups wrote in the order of the groups and their commands. The tests use callbacks
/// written the way the game writes its own and check what comes back, what the callbacks see and what a run allocates.
/// </summary>
internal static unsafe class BatchCullRunTests
{
    /// <summary>What a run may allocate when no callback writes anything: its result and the arrays it hands every callback.</summary>
    private const long EmptyBudgetBytes = 128;

    /// <summary>What a run may allocate besides the draws it returns: the empty run's glue and its result list growing.</summary>
    private const long GlueBudgetBytes = 192;

    private sealed class Emitter(int id, List<int> order)
    {
        public (uint Offset, uint Count)[] Runs = [];
        public int[] Visible = [];
        public ushort[] SplitMasks = [];
        public BatchDrawCommandFlags Flags;
        public byte Layer;
        public BatchID Batch;
        public BatchMaterialID Material;
        public BatchMeshID Mesh;
        public int Calls;
        public BatchCullingViewType SeenView;
        public uint SeenLayerMask;
        public IntPtr SeenUserContext;
        public int SeenPlaneCount;
        public readonly Plane[] SeenPlanes = new Plane[6];

        public JobHandle OnPerformCulling(BatchRendererGroup group, BatchCullingContext context, BatchCullingOutput output, IntPtr userContext)
        {
            order.Add(id);
            Calls++;
            (SeenView, SeenLayerMask, SeenUserContext, SeenPlaneCount) = (context.viewType, context.cullingLayerMask, userContext, context.cullingPlanes.Length);
            for (var i = 0; i < SeenPlaneCount && i < SeenPlanes.Length; i++) SeenPlanes[i] = context.cullingPlanes[i];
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
                    visibleOffset = Runs[i].Offset, visibleCount = Runs[i].Count, batchID = Batch, materialID = Material, meshID = Mesh,
                    submeshIndex = (ushort)(i % 2), splitVisibilityMask = SplitMasks.Length == 0 ? (ushort)255 : SplitMasks[i], flags = Flags,
                };
            }
            result->drawRanges[0] = new BatchDrawRange
            {
                drawCommandsType = BatchDrawCommandType.Direct, drawCommandsBegin = 0, drawCommandsCount = (uint)Runs.Length,
                filterSettings = new BatchFilterSettings { renderingLayerMask = 0x30u + (uint)id, shadowCastingMode = ShadowCastingMode.On, receiveShadows = id % 2 == 0, layer = Layer },
            };
            return default;
        }
    }

    private sealed class Group : IDisposable
    {
        public readonly Emitter Emitter;
        public readonly BatchRendererGroup Brg;
        public readonly Mesh Mesh = new() { vertices = [Vector3.zero, Vector3.right, Vector3.up] };
        public readonly Material Material = new(Material.SpriteLit);
        public readonly GraphicsBuffer Buffer = new(GraphicsBuffer.Target.Raw, 64, 4);

        public Group(int id, List<int> order)
        {
            Emitter = new Emitter(id, order);
            Brg = new BatchRendererGroup(Emitter.OnPerformCulling, (IntPtr)(100 + id));
            var metadata = new NativeArray<MetadataValue>(1, Allocator.Temp);
            metadata[0] = new MetadataValue { NameID = Shader.PropertyToID("unity_ObjectToWorld"), Value = 0x80000060 };
            Emitter.Batch = Brg.AddBatch(metadata, Buffer.bufferHandle);
            metadata.Dispose();
            Emitter.Mesh = Brg.RegisterMesh(Mesh);
            Emitter.Material = Brg.RegisterMaterial(Material);
        }

        public void Dispose()
        {
            Brg.Dispose();
            Buffer.Dispose();
        }
    }

    [ManagedTest("BatchCullRunTests.Run", Library = LibraryUse.Before, InFullRun = true, Order = 276)]
    public static void Run()
    {
        DisunityHost.LoadWorld();
        try
        {
            ReturnsEveryGroupsDrawsInOrderAndTellsEachCallbackTheSameThing();
            Console.WriteLine("PASS: a batch cull returns each group's draws in group and command order and every callback sees the view, planes, mask and user context");
            AnEmptyCullAllocatesOnlyItsGlue();
            Console.WriteLine("PASS: a batch cull whose callbacks write nothing allocates only its glue");
            ACullAllocatesLittleBesidesTheDrawsItReturns();
            Console.WriteLine("PASS: a batch cull allocates little besides the draws it returns");
        }
        finally
        {
            DisunityHost.UnloadWorld();
        }
    }

    private static Group[] Groups(List<int> order, bool writing)
    {
        var groups = new[] { new Group(0, order), new Group(1, order), new Group(2, order) };
        if (!writing) return groups;
        (groups[0].Emitter.Runs, groups[0].Emitter.Visible) = ([(0, 3), (3, 1)], [5, 1, 2, 7]);
        groups[0].Emitter.Layer = 3;
        (groups[2].Emitter.Runs, groups[2].Emitter.Visible, groups[2].Emitter.SplitMasks) = ([(0, 2), (2, 2), (4, 1)], [9, 8, 7, 6, 5], [1, 2, 4]);
        groups[2].Emitter.Flags = BatchDrawCommandFlags.FlipWinding | BatchDrawCommandFlags.HasMotion;
        return groups;
    }

    private static Plane[] SixPlanes() => Enumerable.Range(0, 6).Select(i => new Plane(new Vector3(i + 1, 0, 1), i * 2.5f)).ToArray();

    private static void ReturnsEveryGroupsDrawsInOrderAndTellsEachCallbackTheSameThing()
    {
        var order = new List<int>();
        var groups = Groups(order, writing: true);
        try
        {
            foreach (var (view, mask) in new[] { (BatchCullingViewType.Camera, 0x5u), (BatchCullingViewType.Light, uint.MaxValue) })
            {
                order.Clear();
                var planes = SixPlanes();
                var cull = BatchCull.Run(view, planes, mask);
                Expect.Sequence([0, 1, 2], order, $"{view}: each callback ran once, in the order the groups were made");
                Expect.Equal(mask, cull.LayerMask, $"{view}: the cull keeps its layer mask");
                foreach (var group in groups)
                {
                    var seen = group.Emitter;
                    Expect.That(seen.SeenView == view && seen.SeenLayerMask == mask && seen.SeenUserContext == group.Brg.UserContext, $"{view}: the view, mask and user context");
                    Expect.That(seen.SeenPlaneCount == 6 && seen.SeenPlanes.SequenceEqual(planes), $"{view}: the planes");
                }
                var expected = new List<(int Group, uint[] Visible, int Submesh, ushort Split)>
                {
                    (0, [5, 1, 2], 0, 255), (0, [7], 1, 255), (2, [9, 8], 0, 1), (2, [7, 6], 1, 2), (2, [5], 0, 4),
                };
                Expect.Equal(expected.Count, cull.Draws.Count, $"{view}: the number of draws");
                for (var index = 0; index < expected.Count; index++)
                {
                    var (id, visible, submesh, split) = expected[index];
                    var (draw, group) = (cull.Draws[index], groups[id]);
                    Expect.That(ReferenceEquals(draw.Mesh, group.Mesh) && ReferenceEquals(draw.Material, group.Material), $"{view} draw {index}: the group's mesh and material");
                    Expect.That(ReferenceEquals(draw.Batch, group.Brg.GetBatch(group.Emitter.Batch)), $"{view} draw {index}: the group's batch");
                    Expect.Sequence(visible, draw.Visible, $"{view} draw {index}: the visible instances");
                    Expect.That(draw.Submesh == submesh && draw.SplitVisibilityMask == split && draw.Flags == group.Emitter.Flags, $"{view} draw {index}: submesh, split mask and flags");
                    var filter = draw.Filter;
                    Expect.That(filter.renderingLayerMask == 0x30u + (uint)id && filter.layer == group.Emitter.Layer && filter.receiveShadows == (id % 2 == 0)
                        && filter.shadowCastingMode == ShadowCastingMode.On, $"{view} draw {index}: the draw range's filter settings");
                }
            }
        }
        finally
        {
            foreach (var group in groups) group.Dispose();
        }
    }

    private static long Allocated(Action action, int runs)
    {
        for (var i = 0; i < 8; i++) action();
        var before = GC.GetAllocatedBytesForCurrentThread();
        for (var i = 0; i < runs; i++) action();
        return (GC.GetAllocatedBytesForCurrentThread() - before) / runs;
    }

    private static void AnEmptyCullAllocatesOnlyItsGlue()
    {
        var groups = Groups([], writing: false);
        try
        {
            var planes = SixPlanes();
            var bytes = Allocated(() => BatchCull.Run(BatchCullingViewType.Camera, planes, 0x5), 64);
            Console.WriteLine($"an empty cull of three groups allocates {bytes} bytes");
            Expect.That(bytes <= EmptyBudgetBytes, $"an empty cull of three groups allocated {bytes} bytes, more than {EmptyBudgetBytes}");
        }
        finally
        {
            foreach (var group in groups) group.Dispose();
        }
    }

    private static void ACullAllocatesLittleBesidesTheDrawsItReturns()
    {
        var groups = Groups([], writing: true);
        try
        {
            var planes = SixPlanes();
            var returned = BatchCull.Run(BatchCullingViewType.Light, planes, uint.MaxValue).Draws;
            // The draws and visible arrays are the result, so what they cost is not glue.
            var payload = Allocated(() =>
            {
                var copy = new List<BatchDraw>(returned.Count);
                foreach (var draw in returned) copy.Add(new BatchDraw(draw.Mesh, draw.Material, draw.Submesh, draw.Batch, new uint[draw.Visible.Length], draw.Filter, draw.SplitVisibilityMask, draw.Flags));
            }, 64);
            var bytes = Allocated(() => BatchCull.Run(BatchCullingViewType.Light, planes, uint.MaxValue), 64);
            Console.WriteLine($"a cull of three groups and {returned.Count} draws allocates {bytes} bytes; the draws alone cost about {payload}");
            Expect.That(bytes <= payload + GlueBudgetBytes, $"a cull allocated {bytes} bytes for draws that cost about {payload}, more than {GlueBudgetBytes} over");
        }
        finally
        {
            foreach (var group in groups) group.Dispose();
        }
    }
}
