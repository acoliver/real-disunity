using System.Text;
using Disunity.Hosting;
using Disunity.Native;
using UnityEngine.Rendering;

namespace UnityEngine;

internal static unsafe partial class WorldGraphics
{
    private sealed record BatchNames(byte[] Names, uint[] Words);

    // A batch's metadata and a list's pass tags never change, so their encoded forms are kept with them.
    private static readonly System.Runtime.CompilerServices.ConditionalWeakTable<BatchRendererGroup.Batch, BatchNames> NamesOfBatch = new();
    private static readonly System.Runtime.CompilerServices.ConditionalWeakTable<string[], byte[]> BytesOfTags = new();

    private static BatchNames NamesOf(BatchRendererGroup.Batch batch) => NamesOfBatch.GetValue(batch, static batch => new(
        Encoding.UTF8.GetBytes(string.Join('\0', batch.Metadata.Select(row => Shader.PropertyName(row.NameID) ?? ""))),
        batch.Metadata.Select(row => row.Value).ToArray()));

    private static byte[] BytesOf(string[] tags) => BytesOfTags.GetValue(tags, static tags => Encoding.UTF8.GetBytes(string.Join('\0', tags)));

    /// <summary>Records a draw of a batch: the mesh and material, the window of the batch's buffer (the whole buffer when the batch
    /// named no window), the metadata words by property name, the visible instance indexes and the pass tags of the list drawing it.
    /// A draw whose mesh, material, sub-mesh or buffer is gone, or that the world refuses, is left out and noted once.</summary>
    internal static void RecordDrawBatch(BatchDraw draw, string[] tags, ulong list)
    {
        var (mesh, material, batch) = (draw.Mesh, draw.Material, draw.Batch);
        var buffer = GraphicsBuffer.Find(batch.Buffer);
        if (!mesh || !material || buffer is null || draw.Submesh >= mesh.subMeshCount)
        {
            UndrawnCalls.NoteBatchFailure("a batch draw names a mesh, material, sub-mesh or buffer that no longer exists");
            return;
        }
        var (namesBytes, words) = NamesOf(batch);
        var tagsBytes = BytesOf(tags);
        var record = new DisunityDrawBatch
        {
            mesh = mesh.RendererIdentity,
            material = material.WorldLink.Id,
            buffer = buffer.WorldLink.Id,
            offset = batch.BufferOffset,
            size = batch.WindowSize == 0 ? (ulong)buffer.ByteSize - batch.BufferOffset : batch.WindowSize,
            submesh = (uint)draw.Submesh,
            pass = -1,
            metadata_count = (uint)words.Length,
            names_len = (uint)namesBytes.Length,
            visible_count = (uint)draw.Visible.Length,
            tags_len = (uint)tagsBytes.Length,
            layer = draw.Filter.layer,
            list = list,
            split_visibility_mask = draw.SplitVisibilityMask,
            flags = (uint)draw.Flags,
        };
        try
        {
            fixed (byte* namesPointer = namesBytes)
            fixed (byte* tagsPointer = tagsBytes)
            fixed (uint* wordsPointer = words)
            fixed (uint* visiblePointer = draw.Visible)
                Check(NativeBindings.disunity_offscreen_draw_mesh_batch(World, &record, namesPointer, wordsPointer, visiblePointer, tagsPointer));
        }
        catch (DisunityException refused)
        {
            UndrawnCalls.NoteBatchFailure(refused.Message);
        }
    }
}
