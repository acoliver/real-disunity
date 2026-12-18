using System.Runtime.InteropServices;
using Unity.Collections;

namespace UnityEngine.Rendering;

/// <summary>
/// One draw command a culling callback wrote, resolved against the group that holds its mesh, material and batch: a run of
/// visible instance indexes of one batch drawn with one mesh and material, and the filter settings, split mask and flags of its draw command.
/// </summary>
internal sealed record BatchDraw(Mesh Mesh, Material Material, int Submesh, BatchRendererGroup.Batch Batch, uint[] Visible, BatchFilterSettings Filter,
    ushort SplitVisibilityMask, BatchDrawCommandFlags Flags);

/// <summary>
/// What the live batch renderer groups draw for one view. <see cref="Run"/> asks each group's culling callback, reads the draw
/// commands it wrote and frees the arrays the callback allocated. A list made from the view takes the draws it accepts (see
/// <see cref="BatchListDraws"/>); nothing is asked again per list.
/// </summary>
internal sealed class BatchCull
{
    private BatchCull(IReadOnlyList<BatchDraw> draws, uint layerMask) => (Draws, LayerMask) = (draws, layerMask);

    internal IReadOnlyList<BatchDraw> Draws { get; }

    /// <summary>The culling mask the view was culled with.</summary>
    internal uint LayerMask { get; }

    /// <summary>Asks every live group's callback to cull for the view, in the order the groups were made. Each callback gets the
    /// same planes and its own empty output; the draws all groups wrote come back in one list.</summary>
    internal static BatchCull Run(BatchCullingViewType view, ReadOnlySpan<Plane> planes, uint layerMask)
    {
        var groups = BatchRendererGroup.LiveGroups();
        if (groups.Length == 0) return new BatchCull([], layerMask);
        var array = new NativeArray<Plane>(planes.Length, Allocator.Temp);
        for (var index = 0; index < planes.Length; index++) array[index] = planes[index];
        var output = new NativeArray<BatchCullingOutputDrawCommands>(1, Allocator.TempJob);
        try
        {
            var context = new BatchCullingContext { viewType = view, cullingPlanes = array, cullingLayerMask = layerMask };
            var draws = new List<BatchDraw>();
            foreach (var group in groups) group.Cull(context, output, draws);
            return new BatchCull(draws, layerMask);
        }
        finally
        {
            output.Dispose();
            array.Dispose();
        }
    }
}

/// <summary>Reads the draw commands a culling callback wrote: each command of each draw range, resolved through the group's
/// registrations to the mesh, material and batch it names, with the visible instance indexes it covers.</summary>
internal static unsafe class BatchOutputReader
{
    internal static void Read(BatchRendererGroup group, in BatchCullingOutputDrawCommands output, List<BatchDraw> draws)
    {
        var lastIds = default((BatchMeshID, BatchMaterialID, BatchID));
        var last = default((Mesh?, Material?, BatchRendererGroup.Batch?));
        for (var index = 0; index < output.drawRangeCount; index++)
        {
            var range = output.drawRanges[index];
            var end = Math.Min((long)range.drawCommandsBegin + range.drawCommandsCount, output.drawCommandCount);
            for (var command = (long)range.drawCommandsBegin; command < end; command++)
            {
                if (Resolve(group, output, output.drawCommands[command], range.filterSettings, ref lastIds, ref last) is { } draw) draws.Add(draw);
            }
        }
    }

    /// <summary>The draw a command names, or null for a command that draws nothing or names what the group does not hold or
    /// visible instances the callback did not write; the last two are noted once.</summary>
    private static BatchDraw? Resolve(BatchRendererGroup group, in BatchCullingOutputDrawCommands output, BatchDrawCommand command, BatchFilterSettings filter,
        ref (BatchMeshID, BatchMaterialID, BatchID) lastIds, ref (Mesh?, Material?, BatchRendererGroup.Batch?) last)
    {
        if (command.visibleCount == 0) return null;
        var ids = (command.meshID, command.materialID, command.batchID);
        if (ids != lastIds || last.Item1 is null)
        {
            // Commands of one callback usually repeat their mesh, material and batch, so each distinct triple is looked up once.
            last = group.Resolve(command.meshID, command.materialID, command.batchID);
            lastIds = ids;
        }
        var (mesh, material, batch) = last;
        if (mesh is null || material is null || batch is null)
        {
            UndrawnCalls.NoteBatchFailure("a draw command names a mesh, material or batch the group does not hold");
            return null;
        }
        if ((long)command.visibleOffset + command.visibleCount > output.visibleInstanceCount)
        {
            UndrawnCalls.NoteBatchFailure("a draw command names visible instances past the ones the callback wrote");
            return null;
        }
        var visible = new uint[command.visibleCount];
        new ReadOnlySpan<int>(output.visibleInstances + command.visibleOffset, visible.Length).CopyTo(MemoryMarshal.Cast<uint, int>(visible.AsSpan()));
        return new BatchDraw(mesh, material, command.submeshIndex, batch, visible, filter, command.splitVisibilityMask, command.flags);
    }
}
