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
        GraphicsSnapshotFixture.LoadWorld();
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
        finally { GraphicsSnapshotFixture.UnloadWorld(); }
    }

    private static ComputeBuffer Filled(byte[]? payload = null)
    {
        var buffer = new ComputeBuffer(4, 4, ComputeBufferType.Structured);
        buffer.SetData(payload ?? Payload);
        return buffer;
    }

    private static void CaptureAfterDrawing(params Material[] materials)
    {
        var mesh = new Mesh();
        mesh.vertices = [new Vector3(0, 0, 0), new Vector3(1, 0, 0), new Vector3(0, 1, 0)];
        mesh.triangles = [0, 1, 2];
        using var buffer = new CommandBuffer();
        foreach (var material in materials) buffer.DrawMesh(mesh, Matrix4x4.identity, material);
        Graphics.ExecuteCommandBuffer(buffer);
        GraphicsSnapshotFixture.Capture();
    }

    private static void ExpectBinding(Material material, string name, ComputeBuffer? buffer = null) =>
        GraphicsSnapshotFixture.Check(name, material.WorldLink.Id, buffer?.WorldLink.Id ?? 0);

    private static void ABufferSetBeforeTheWorldMaterialExistsReachesTheWorld()
    {
        var material = new Material(Material.SpriteLit);
        using var buffer = Filled();
        material.SetBuffer("_Properties", buffer);
        CaptureAfterDrawing(material);
        ExpectBinding(material, "_Properties", buffer);
        Console.WriteLine("PASS: a buffer set on a Material before it has a world material reaches the world with the material");
    }

    private static void ABufferSetAfterTheWorldMaterialExistsReachesTheWorld()
    {
        var material = new Material(Material.SpriteLit);
        _ = material.WorldLink;
        using var buffer = Filled();
        material.SetBuffer(Shader.PropertyToID("_Late"), buffer);
        CaptureAfterDrawing(material);
        ExpectBinding(material, "_Late", buffer);
        Console.WriteLine("PASS: a buffer set on a Material that already has a world material reaches the world at once");
    }

    private static void ASharedBufferIsCopiedOnce()
    {
        var (first, second) = (new Material(Material.SpriteLit), new Material(Material.SpriteLit));
        using var buffer = Filled();
        first.SetBuffer("_Properties", buffer);
        second.SetBuffer("_Shared", buffer);
        CaptureAfterDrawing(first, second);
        ExpectBinding(first, "_Properties", buffer);
        ExpectBinding(second, "_Shared", buffer);
        Console.WriteLine("PASS: a buffer two materials bind is in the frame's snapshot once");
    }

    private static void ANullOrReleasedBufferRemovesTheBinding()
    {
        var material = new Material(Material.SpriteLit);
        using var kept = Filled();
        material.SetBuffer("_Properties", kept);
        _ = material.WorldLink;
        material.SetBuffer("_Properties", (ComputeBuffer)null!);
        CaptureAfterDrawing(material);
        ExpectBinding(material, "_Properties");
        var released = Filled();
        material.SetBuffer("_Gone", released);
        released.Release();
        material.SetBuffer("_Gone", released);
        CaptureAfterDrawing(material);
        ExpectBinding(material, "_Gone");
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
        CaptureAfterDrawing(material);
        ExpectBinding(material, "_Properties");
        ExpectBinding(material, "_Managed");
        Console.WriteLine("PASS: a GraphicsBuffer set on a Material is kept by the material, not bound, and unbinds the name it replaces");
    }

    private static void ACopiedMaterialCarriesItsBuffers()
    {
        var source = new Material(Material.SpriteLit);
        using var buffer = Filled();
        source.SetBuffer("_Properties", buffer);
        var copy = new Material(source);
        CaptureAfterDrawing(copy);
        ExpectBinding(copy, "_Properties", buffer);
        var target = new Material(Material.SpriteLit);
        _ = target.WorldLink;
        target.CopyPropertiesFromMaterial(source);
        CaptureAfterDrawing(target);
        ExpectBinding(target, "_Properties", buffer);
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
