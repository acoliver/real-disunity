using System.Text;
using Disunity.Hosting;
using Disunity.Native;
using UnityEngine;
using UnityEngine.Rendering;
using static GraphicsTestSupport;

/// <summary>Material.SetBuffer with a compute buffer binds the buffer to the property name of the material the world draws with:
/// a draw of the material makes the graphics snapshot carry the binding and the buffer's contents once, whenever the binding was
/// made. A null buffer, a released buffer and a GraphicsBuffer, which a material does not bind, leave no binding in the world.</summary>
internal static unsafe class MaterialBufferTests
{
    private static readonly byte[] Payload = [0xA1, 0xB2, 0xC3, 0xD4, 0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88, 0x99, 0xAA, 0xBB, 0xCC];

    [ManagedTest("MaterialBufferTests.Run", Library = LibraryUse.Before, TypedGraphics = true, InFullRun = true, Order = 144)]

    public static void Run()
    {
        DisunityHost.LoadWorld();
        try
        {
            ABufferSetBeforeTheWorldMaterialExistsReachesTheWorld();
            ABufferSetAfterTheWorldMaterialExistsReachesTheWorld();
            ASharedBufferIsCopiedOnce();
            ANullOrReleasedBufferRemovesTheBinding();
            AGraphicsBufferIsNotBoundAndUnbindsTheNameItReplaces();
            ACopiedMaterialCarriesItsBuffers();
            TheWorldRefusesABufferItDoesNotHold();
        }
        finally { DisunityHost.UnloadWorld(); }
    }

    private static ComputeBuffer Filled(byte[]? payload = null)
    {
        var buffer = new ComputeBuffer(4, 4, ComputeBufferType.Structured);
        buffer.SetData(payload ?? Payload);
        return buffer;
    }

    private sealed record Snapshot(GraphicsProbe.Frame Typed, byte[] Bytes)
    {
        internal int MaterialCount(string name) => PublicGraphicsSnapshotBytes.Count(Bytes, "MATL", Encoding.UTF8.GetBytes(name));
        internal int PayloadCount() => PublicGraphicsSnapshotBytes.Count(Bytes, "CBUF", Payload);
    }

    /// <summary>Draws with the materials, then takes the frame's graphics snapshot, which drains the frame's work.</summary>
    private static Snapshot SnapshotAfterDrawing(params Material[] materials)
    {
        var mesh = new Mesh();
        mesh.vertices = [new Vector3(0, 0, 0), new Vector3(1, 0, 0), new Vector3(0, 1, 0)];
        mesh.triangles = [0, 1, 2];
        using var buffer = new CommandBuffer();
        foreach (var material in materials) buffer.DrawMesh(mesh, Matrix4x4.identity, material);
        Graphics.ExecuteCommandBuffer(buffer);
        var typed = GraphicsProbe.Observe(GraphicsProbe.Sections.MaterialBuffers);
        Graphics.ExecuteCommandBuffer(buffer);
        return new(typed, PublicGraphicsSnapshotBytes.Snapshot(DisunityHost.WorldHandle));
    }

    private static void ExpectBinding(Snapshot frame, Material material, string name, ComputeBuffer buffer)
    {
        Expect.Equal(buffer.WorldLink.Id, frame.Typed.Materials[material.WorldLink.Id][name], $"material binds {name} to the original buffer");
        Expect.Equal(1, frame.MaterialCount(name), $"{name} occurs once in MATL");
        Expect.Equal(1, frame.Typed.Materials.Values.Count(bindings => bindings.ContainsKey(name)), $"{name} occurs once across all snapshot materials");
    }

    private static void ExpectOnlyBuffer(Snapshot frame, ComputeBuffer buffer)
    {
        Expect.Sequence(new[] { buffer.WorldLink.Id }, frame.Typed.Buffers.Keys, "only the referenced compute buffer is included, once");
        Expect.Sequence(Payload, frame.Typed.Buffers[buffer.WorldLink.Id], "the referenced buffer carries its exact payload");
        Expect.Equal(1, frame.PayloadCount(), "the payload occurs once in CBUF");
    }

    private static void ABufferSetBeforeTheWorldMaterialExistsReachesTheWorld()
    {
        var material = new Material(Material.SpriteLit);
        using var buffer = Filled();
        material.SetBuffer("_Properties", buffer);
        var snapshot = SnapshotAfterDrawing(material);
        ExpectBinding(snapshot, material, "_Properties", buffer);
        ExpectOnlyBuffer(snapshot, buffer);
        Console.WriteLine("PASS: a buffer set on a Material before it has a world material reaches the world with the material");
    }

    private static void ABufferSetAfterTheWorldMaterialExistsReachesTheWorld()
    {
        var material = new Material(Material.SpriteLit);
        _ = material.WorldLink;
        using var buffer = Filled();
        material.SetBuffer(Shader.PropertyToID("_Late"), buffer);
        var snapshot = SnapshotAfterDrawing(material);
        ExpectBinding(snapshot, material, "_Late", buffer);
        ExpectOnlyBuffer(snapshot, buffer);
        Console.WriteLine("PASS: a buffer set on a Material that already has a world material reaches the world at once");
    }

    private static void ASharedBufferIsCopiedOnce()
    {
        var (first, second) = (new Material(Material.SpriteLit), new Material(Material.SpriteLit));
        using var buffer = Filled();
        first.SetBuffer("_Properties", buffer);
        second.SetBuffer("_Shared", buffer);
        var snapshot = SnapshotAfterDrawing(first, second);
        ExpectBinding(snapshot, first, "_Properties", buffer);
        ExpectBinding(snapshot, second, "_Shared", buffer);
        ExpectOnlyBuffer(snapshot, buffer);
        snapshot.Typed.Materials[first.WorldLink.Id].Add("_Shared", buffer.WorldLink.Id);
        snapshot.Typed.Materials[second.WorldLink.Id].Add("_Properties", buffer.WorldLink.Id);
        foreach (var (material, name) in new[] { (first, "_Properties"), (second, "_Shared") })
        {
            var error = Expect.Catch<InvalidOperationException>(
                () => ExpectBinding(snapshot, material, name, buffer),
                $"both materials carrying {name} must fail even when the correct material binds it");
            Expect.That(error.Message.Contains(name, StringComparison.Ordinal), "the duplicate binding diagnostic names the property");
        }
        Console.WriteLine("PASS: a buffer two materials bind is in the frame's snapshot once");
    }

    private static void ANullOrReleasedBufferRemovesTheBinding()
    {
        var material = new Material(Material.SpriteLit);
        using var kept = Filled();
        material.SetBuffer("_Properties", kept);
        _ = material.WorldLink;
        material.SetBuffer("_Properties", (ComputeBuffer)null!);
        var snapshot = SnapshotAfterDrawing(material);
        Expect.That(!snapshot.Typed.Materials[material.WorldLink.Id].ContainsKey("_Properties"), "a null buffer unbinds the name");
        Expect.Equal(0, snapshot.MaterialCount("_Properties"), "_Properties is absent from MATL");
        Expect.Equal(0, snapshot.Typed.Buffers.Count, "and nothing of the buffer reaches the frame");
        Expect.Equal(0, snapshot.PayloadCount(), "the payload is absent from CBUF");
        var released = Filled();
        material.SetBuffer("_Gone", released);
        released.Release();
        material.SetBuffer("_Gone", released);
        var afterRelease = SnapshotAfterDrawing(material);
        Expect.That(!afterRelease.Typed.Materials[material.WorldLink.Id].ContainsKey("_Gone"), "a released buffer binds nothing");
        Expect.Equal(0, afterRelease.MaterialCount("_Gone"), "_Gone is absent from MATL");
        Expect.Equal(0, afterRelease.Typed.Buffers.Count, "the released buffer is absent");
        Console.WriteLine("PASS: SetBuffer with a null or released buffer removes the binding from the world");
    }

    private static void AGraphicsBufferIsNotBoundAndUnbindsTheNameItReplaces()
    {
        var material = new Material(Material.SpriteLit);
        using var compute = Filled();
        using var graphics = new GraphicsBuffer(GraphicsBuffer.Target.Structured, 4, 4);
        material.SetBuffer("_Properties", compute);
        _ = material.WorldLink;
        material.SetBuffer("_Properties", graphics);
        material.SetBuffer("_Managed", graphics);
        Ensure(material.HasBuffer("_Properties") && material.HasBuffer("_Managed"), "the material still reports both buffers");
        var snapshot = SnapshotAfterDrawing(material);
        Expect.That(!snapshot.Typed.Materials[material.WorldLink.Id].ContainsKey("_Properties"), "a GraphicsBuffer replaces the compute buffer's binding");
        Expect.Equal(0, snapshot.MaterialCount("_Properties"), "_Properties is absent from MATL");
        Expect.That(!snapshot.Typed.Materials[material.WorldLink.Id].ContainsKey("_Managed"), "a material does not bind a GraphicsBuffer");
        Expect.Equal(0, snapshot.MaterialCount("_Managed"), "_Managed is absent from MATL");
        Expect.Equal(0, snapshot.Typed.Buffers.Count, "nothing of either buffer reaches the frame");
        Expect.Equal(0, snapshot.PayloadCount(), "the payload is absent from CBUF");
        Console.WriteLine("PASS: a GraphicsBuffer set on a Material is kept by the material, not bound, and unbinds the name it replaces");
    }

    private static void ACopiedMaterialCarriesItsBuffers()
    {
        var source = new Material(Material.SpriteLit);
        using var buffer = Filled();
        source.SetBuffer("_Properties", buffer);
        var copy = new Material(source);
        var snapshot = SnapshotAfterDrawing(copy);
        ExpectBinding(snapshot, copy, "_Properties", buffer);
        ExpectOnlyBuffer(snapshot, buffer);
        var target = new Material(Material.SpriteLit);
        _ = target.WorldLink;
        target.CopyPropertiesFromMaterial(source);
        var copied = SnapshotAfterDrawing(target);
        ExpectBinding(copied, target, "_Properties", buffer);
        ExpectOnlyBuffer(copied, buffer);
        Console.WriteLine("PASS: a material made from another, or given its properties, binds the same buffers in the world");
    }

    private static void TheWorldRefusesABufferItDoesNotHold()
    {
        var material = new Material(Material.SpriteLit);
        var (world, id, name) = (DisunityHost.WorldHandle, material.WorldLink.Id, Encoding.UTF8.GetBytes("_Properties"));
        fixed (byte* pointer = name)
        {
            var unknown = NativeBindings.disunity_material_set_buffer(world, id, pointer, (uint)name.Length, 0x0000_7777_0000_7777);
            Ensure(unknown.code != 0, "a buffer id the world never issued is refused");
            var unbound = NativeBindings.disunity_material_set_buffer(world, id, pointer, (uint)name.Length, 0);
            Expect.Equal(0, unbound.code, "buffer 0 removes a binding that is not there");
        }
        Console.WriteLine("PASS: disunity_material_set_buffer refuses a buffer the world does not hold");
    }
}
