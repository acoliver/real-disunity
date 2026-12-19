using System.Buffers.Binary;

namespace UnityEngine.Rendering;

public sealed partial class CommandBuffer
{
    private const string IndirectMember = "CommandBuffer.DrawMeshInstancedIndirect";
    private const int ArgsInts = 5;
    private const int ArgsBytes = ArgsInts * sizeof(int);

    /// <summary>Records a draw of one sub-mesh as many times as the args buffer says when the command buffer runs. The five integers
    /// at <paramref name="argsOffset"/> are the index count per instance, the instance count, the start index, the base vertex and
    /// the start instance. The call refuses what <see cref="DrawMesh(Mesh, Matrix4x4, Material, int, int, MaterialPropertyBlock?)"/>
    /// refuses, and a null args buffer or an offset that is negative, not a multiple of 4 or leaves fewer than five integers throws
    /// <see cref="ArgumentException"/>. The draw uses the identity matrix and the property block as it is copied now.
    /// <para>Args the CPU wrote are read each time the buffer runs and the draw is recorded as a <c>DrawMesh</c> of that many
    /// instances; zero instances is a draw of nothing that keeps its place. The engine draws whole sub-meshes from instance 0, so an
    /// index count or start index that is not the sub-mesh's, a base vertex that is not its base vertex, a start instance other than
    /// 0 or a negative instance count throws <see cref="NotSupportedException"/> naming the field and records nothing. A buffer that
    /// is bound to a compute kernel with <see cref="ComputeShader.SetBuffer(int, string, ComputeBuffer)"/> may be written on the GPU,
    /// so its CPU copy is not read: the draw is recorded with the buffer and the byte offset, and the host reads the five integers
    /// where the kernel wrote them. A buffer a kernel wrote to without being bound that way is not detected. A released args buffer
    /// throws <see cref="ObjectDisposedException"/> when the buffer runs.</para></summary>
    public void DrawMeshInstancedIndirect(Mesh mesh, int submeshIndex, Material material, int shaderPass, ComputeBuffer bufferWithArgs,
        int argsOffset, MaterialPropertyBlock? properties)
    {
        ThrowIfReleased();
        ArgumentNullException.ThrowIfNull(mesh);
        ArgumentNullException.ThrowIfNull(material);
        var block = CheckedBlock(mesh, material, (submeshIndex, shaderPass), properties, IndirectMember);
        ThrowIfArgsCannotBeHeld(bufferWithArgs, argsOffset);
        Record(() => DrawIndirectNow(mesh, material, (submeshIndex, shaderPass), block, bufferWithArgs, argsOffset));
    }

    /// <summary>The draw as the buffer runs it. Args the CPU wrote are read now and recorded as an instance count. Args in a buffer a
    /// compute kernel is bound to are not read: the draw is recorded with the buffer and offset, and the host reads the five integers
    /// on the GPU where the kernel wrote them. A released buffer throws before the block is staged.</summary>
    private static void DrawIndirectNow(Mesh mesh, Material material, (int Submesh, int Pass) draw, PropertyStore? block, ComputeBuffer args, int argsOffset)
    {
        if (!args.BoundToKernel)
        {
            DrawNow(mesh, Matrix4x4.identity, material, draw, block, IndirectMember, () => InstanceCount(args, argsOffset, mesh, draw.Submesh));
            return;
        }
        ThrowIfDestroyed(mesh, material, IndirectMember);
        ThrowIfSubMeshOutside(mesh, draw.Submesh, IndirectMember);
        var (identity, world, link) = (mesh.RendererIdentity, material.WorldLink.Id, args.WorldLink);
        if (block is not null) WorldGraphics.StageDrawBlock(block);
        WorldGraphics.RecordDrawMeshIndirect(identity, Matrix4x4.identity, world, draw, link, (ulong)argsOffset);
    }

    private static void ThrowIfArgsCannotBeHeld(ComputeBuffer? args, int argsOffset)
    {
        if (args is null) throw new ArgumentException($"{IndirectMember}: the args buffer is null", "bufferWithArgs");
        if (argsOffset < 0 || argsOffset % sizeof(int) != 0)
            throw new ArgumentException($"{IndirectMember}: the args offset {argsOffset} is not a non-negative multiple of 4", nameof(argsOffset));
        var size = (long)args.count * args.stride;
        if (argsOffset + (long)ArgsBytes > size)
            throw new ArgumentException($"{IndirectMember}: {ArgsInts} integers at byte {argsOffset} do not fit an args buffer of {size} bytes", nameof(argsOffset));
    }

    /// <summary>The instance count of the args at <paramref name="argsOffset"/>, after checking that they draw the whole sub-mesh
    /// from instance 0 and that the CPU copy of the buffer is the one the draw will use.</summary>
    private static uint InstanceCount(ComputeBuffer args, int argsOffset, Mesh mesh, int submeshIndex)
    {
        var bytes = new byte[ArgsBytes];
        args.ReadWritten(argsOffset, bytes);
        int Argument(int index) => BinaryPrimitives.ReadInt32LittleEndian(bytes.AsSpan(index * sizeof(int)));
        RequireEqual("index count", Argument(0), (int)mesh.GetIndexCount(submeshIndex), submeshIndex);
        RequireEqual("start index", Argument(2), (int)mesh.GetIndexStart(submeshIndex), submeshIndex);
        RequireEqual("base vertex", Argument(3), unchecked((int)mesh.GetBaseVertex(submeshIndex)), submeshIndex);
        RequireEqual("start instance", Argument(4), 0, submeshIndex);
        var instances = Argument(1);
        if (instances < 0) throw new NotSupportedException($"{IndirectMember}: the instance count {instances} is negative");
        return (uint)instances;
    }

    private static void RequireEqual(string field, int given, int expected, int submeshIndex)
    {
        if (given != expected)
            throw new NotSupportedException($"{IndirectMember}: the {field} {given} is not {expected}, the {field} of sub-mesh {submeshIndex}; only whole sub-meshes from instance 0 are drawn");
    }
}
