using Disunity.Hosting;
using Unity.Collections;
using UnityEngine;
using static ComputeTestSupport;

/// <summary>ComputeBuffer contents: SetData and GetData move bytes through the world's compute buffer, GetData of a buffer a kernel binds flushes first,
/// and the shape is checked by the world.</summary>
internal static class ComputeBufferTests
{
    private struct Packed
    {
        public uint data;
    }

    [ManagedTest("ComputeBufferTests.Run", Library = LibraryUse.Before, TypedGraphics = true, InFullRun = true, Order = 250)]

    public static void Run()
    {
        DisunityHost.LoadWorld();
        try
        {
            SetDataThenGetDataRoundTrips();
            Console.WriteLine("PASS: ComputeBuffer.SetData followed by GetData round-trips arrays, lists, native arrays and offsets");
            RangesAreChecked();
            Console.WriteLine("PASS: ComputeBuffer SetData and GetData refuse a range outside the array or the buffer, counted in bytes of the array's elements");
            ElementsNeedNotMatchTheStride();
            Console.WriteLine("PASS: ComputeBuffer SetData and GetData move the bytes of elements of any size, as long as the byte range fits the buffer");
            GetDataOfABufferNoKernelBindsDoesNotFlush();
            Console.WriteLine("PASS: GetData of a ComputeBuffer or GraphicsBuffer no kernel binds reads the CPU contents and leaves pending GPU work for a later flush");
            GetDataFlushesAndReadsWhatTheHostWrote();
            Console.WriteLine("PASS: ComputeBuffer.GetData runs the GPU flush before it copies, and a flush that fails is logged once per reason and GetData returns the CPU contents");
            ReleaseAndShape();
            Console.WriteLine("PASS: a released ComputeBuffer refuses contents calls and keeps its shape, and the world refuses an unusable shape");
            ABufferBindingBelongsToItsWorld();
            Console.WriteLine("PASS: a ComputeBuffer binding from a replaced world does not flush the new world's work, but a current binding does");
        }
        finally
        {
            Unregister(DisunityHost.WorldHandle);
            DisunityHost.UnloadWorld();
        }
    }

    private static void SetDataThenGetDataRoundTrips()
    {
        Reset(Behavior.Nothing);
        using var buffer = new ComputeBuffer(4, 4);
        Expect.Sequence(new[] { 0, 0, 0, 0 }, Get(buffer), "a new buffer is zeroed");
        buffer.SetData(new[] { 1, 2, 3, 4 });
        Expect.Sequence(new[] { 1, 2, 3, 4 }, Get(buffer), "an array round-trips");
        buffer.SetData(new List<int> { 9, 8 });
        Expect.Sequence(new[] { 9, 8, 3, 4 }, Get(buffer), "a list writes from the start");
        buffer.SetData(new[] { 10, 11, 12, 13 }, 1, 2, 2);
        Expect.Sequence(new[] { 9, 8, 11, 12 }, Get(buffer), "an offset array range lands at the buffer offset");
        using (var native = new NativeArray<int>(new[] { 5, 6, 7 }, Allocator.Temp))
        {
            buffer.SetData(native);
            Expect.Sequence(new[] { 5, 6, 7, 12 }, Get(buffer), "a native array writes from the start");
            buffer.SetData(native, 2, 3, 1);
            Expect.Sequence(new[] { 5, 6, 7, 7 }, Get(buffer), "a native array range lands at the buffer offset");
        }
        var part = new int[5];
        buffer.GetData(part, 1, 2, 2);
        Expect.Sequence(new[] { 0, 7, 7, 0, 0 }, part, "GetData with offsets fills the array range only");
        using var packed = new ComputeBuffer(2, 4);
        packed.SetData(new[] { new Packed { data = 0xDEADBEEF }, new Packed { data = 7 } });
        var back = new Packed[2];
        packed.GetData(back);
        Expect.Equal(0xDEADBEEFu, back[0].data, "a struct array round-trips");
        Expect.Equal(7u, back[1].data, "the second struct");
        using var wide = new ComputeBuffer(2, 16);
        wide.SetData(new[] { new Vector4(1, 2, 3, 4), new Vector4(5, 6, 7, 8) });
        var vectors = new Vector4[2];
        wide.GetData(vectors);
        Expect.That(vectors[1] == new Vector4(5, 6, 7, 8), "vectors round-trip at a stride of 16");
    }

    private static int[] Get(ComputeBuffer buffer)
    {
        var data = new int[buffer.count];
        buffer.GetData(data);
        return data;
    }

    private static void RangesAreChecked()
    {
        using var buffer = new ComputeBuffer(4, 4);
        Expect.Throws<ArgumentException>(() => buffer.SetData(new long[3]), "24 bytes in a buffer of 16");
        Expect.Throws<ArgumentException>(() => buffer.GetData(new byte[17]), "17 bytes from a buffer of 16");
        Expect.Throws<ArgumentException>(() => buffer.SetData(new int[5]), "more elements than the buffer holds");
        Expect.Throws<ArgumentException>(() => buffer.SetData(new int[2], 0, 3, 2), "a range that runs past the end of the buffer");
        Expect.Throws<ArgumentException>(() => buffer.SetData(new long[1], 0, 2, 1), "an 8 byte element at byte 16 of a buffer of 16");
        Expect.Throws<ArgumentOutOfRangeException>(() => buffer.SetData(new int[2], 1, 0, 2), "a range that runs past the end of the array");
        Expect.Throws<ArgumentOutOfRangeException>(() => buffer.SetData(new int[2], -1, 0, 1), "a negative array start");
        Expect.Throws<ArgumentOutOfRangeException>(() => buffer.GetData(new int[2], 0, -1, 1), "a negative buffer start");
        Expect.Throws<ArgumentOutOfRangeException>(() => buffer.SetData(new List<int> { 1 }, 0, 0, 2), "a list range past its end");
        Expect.Throws<ArgumentNullException>(() => buffer.SetData((Array)null!), "a null array");
        Expect.Throws<ArgumentException>(() => buffer.SetData(new[] { "a" }), "an element type without a fixed size");
        Expect.Sequence(new[] { 0, 0, 0, 0 }, Get(buffer), "rejected calls wrote nothing");
    }

    private static unsafe void GetDataFlushesAndReadsWhatTheHostWrote()
    {
        var world = DisunityHost.WorldHandle;
        var shader = Planned(TerrainPlan);
        using var buffer = new ComputeBuffer(4, 4);
        buffer.SetData(new[] { 1, 1, 1, 1 });
        Reset(Behavior.ExecuteDispatches);
        Register(world);
        shader.SetBuffer(0, "_Output", buffer);
        shader.Dispatch(0, 3, 2, 1);
        Expect.Equal(0, Flushes, "the flush runs when a result is read, not when the work is recorded");
        Expect.Sequence(new[] { 6, 1, 1, 1 }, Get(buffer), "GetData sees what the executor wrote for the dispatch (kernel 0 plus 3 x 2 x 1 groups)");
        Expect.Equal(1, Flushes, "one GetData flushes once");
        Expect.Equal(1, Executed.Count, "the executor took the one dispatch");
        Expect.That(BindingNames.Contains("_Output"), "the executor read the buffer binding of the dispatch");
        Get(buffer);
        Expect.Equal(1, Flushes, "a GetData with nothing pending does not call the host");
        Expect.Equal(1, Executed.Count, "work already taken does not run again");
        Reset(Behavior.Fail);
        // A failed flush leaves the dispatch pending, so each GetData below asks the host again.
        shader.Dispatch(0, 3, 2, 1);
        using (var log = new GraphicsTestSupport.LogRecorder())
        {
            Expect.Sequence(new[] { 6, 1, 1, 1 }, Get(buffer), "a failed flush does not fail GetData, which returns the CPU contents");
            Expect.Sequence(new[] { 6, 1, 1, 1 }, Get(buffer), "the same failure again");
            var reasons = log.Messages.Where(message => message.Contains("the executor has no device")).ToArray();
            Expect.Equal(1, reasons.Length, "the same reason is logged once: " + string.Join("|", log.Messages));
            Expect.That(reasons[0].StartsWith("Warning: ") && reasons[0].Contains("GPU flush"), "the warning names the flush and carries the host's text: " + reasons[0]);
            FailureText = "the device is lost";
            Get(buffer);
            Get(buffer);
            Expect.Equal(1, log.Messages.Count(message => message.Contains("the device is lost")), "a different reason is logged, once");
            Expect.Equal(2, log.Messages.Count, "two distinct reasons make two warnings");
        }
        Reset(Behavior.Nothing);
        Unregister(world);
        Expect.Sequence(new[] { 6, 1, 1, 1 }, Get(buffer), "with no executor GetData returns the CPU contents");
        Expect.Equal(0, Flushes, "an unregistered executor is not called");
    }

    private static void ABufferBindingBelongsToItsWorld()
    {
        using var buffer = new ComputeBuffer(1, 20, ComputeBufferType.DrawIndirect);
        Planned(TerrainPlan).SetBuffer(0, "_Output", buffer);
        CommandBufferMeshLifecycleTests.ReloadWorld();

        Reset(Behavior.ExecuteDispatches);
        Register(DisunityHost.WorldHandle);
        var shader = Planned(TerrainPlan);
        using var unrelated = new ComputeBuffer(4, 4);
        unrelated.SetData(new[] { 21, 22, 23, 24 });
        shader.SetBuffer(0, "_Output", unrelated);
        shader.Dispatch(0, 3, 2, 1);

        var rewritten = new[] { 3, 13, 0, 0, 0 };
        var result = new int[5];
        buffer.SetData(rewritten);
        buffer.GetData(result);
        Expect.Sequence(rewritten, result, "the replacement world reads the CPU-written indirect arguments");
        Expect.Equal(0, Flushes, "a binding in the replaced world does not flush unrelated current-world work");
        Expect.Sequence(new[] { 6, 22, 23, 24 }, Get(unrelated), "the unrelated dispatch still writes its current-world buffer");
        Expect.Equal(1, Flushes, "the unrelated buffer read flushes once");
        Expect.Equal(1, Executed.Count, "the unrelated dispatch runs once");
        Expect.That(BindingNames.Contains("_Output"), "the callback observed the unrelated current-world binding");

        shader.SetBuffer(0, "_Output", buffer);
        shader.Dispatch(0, 3, 2, 1);
        Expect.Equal(1, Flushes, "binding and dispatch alone leave the work pending");
        buffer.GetData(result);
        Expect.Sequence(new[] { 6, 13, 0, 0, 0 }, result, "the rebound buffer reads its dispatch output");
        Expect.Equal(2, Flushes, "rebinding the wrapper causes one more flush");
        Expect.Equal(2, Executed.Count, "each dispatch ran once");

        var source = new Texture2D(2, 2);
        var target = new RenderTexture(2, 2, 0);
        try
        {
            Graphics.Blit(source, target);
            Expect.Equal(2, Flushes, "the blit waits for the read");
            buffer.GetData(result);
            Expect.Sequence(new[] { 6, 13, 0, 0, 0 }, result, "the queued blit leaves the indirect arguments intact");
            Expect.Equal(3, Flushes, "the queued blit causes one more flush");
            Expect.Equal(2, Executed.Count, "the blit flush contains no dispatch");
        }
        finally
        {
            UnityEngine.Object.DestroyImmediate(target);
            UnityEngine.Object.DestroyImmediate(source);
        }
    }

    // Only a kernel writes a buffer on the GPU: draws refuse writable storage buffers. A buffer no kernel binds holds what the CPU
    // wrote, so reading it needs no flush, and the pending work waits for the frame's own.
    private static void GetDataOfABufferNoKernelBindsDoesNotFlush()
    {
        var world = DisunityHost.WorldHandle;
        var shader = Planned(TerrainPlan);
        using var bound = new ComputeBuffer(4, 4);
        using var plain = new ComputeBuffer(4, 4);
        using var graphics = new GraphicsBuffer(GraphicsBuffer.Target.Structured, 4, 4);
        bound.SetData(new[] { 1, 1, 1, 1 });
        plain.SetData(new[] { 5, 6, 7, 8 });
        graphics.SetData(new[] { 9, 10, 11, 12 });
        Reset(Behavior.ExecuteDispatches);
        Register(world);
        shader.SetBuffer(0, "_Output", bound);
        shader.Dispatch(0, 3, 2, 1);
        Expect.Sequence(new[] { 5, 6, 7, 8 }, Get(plain), "a ComputeBuffer no kernel binds reads what the CPU wrote");
        var read = new int[4];
        graphics.GetData(read);
        Expect.Sequence(new[] { 9, 10, 11, 12 }, read, "a GraphicsBuffer reads what the CPU wrote");
        Expect.Equal(0, Flushes, "reading buffers no kernel binds leaves the dispatch pending");
        Expect.Sequence(new[] { 6, 1, 1, 1 }, Get(bound), "the bound buffer still sees the dispatch");
        Expect.Equal(1, Flushes, "the bound buffer's read flushes once");
        Reset(Behavior.Nothing);
        Unregister(world);
    }

    private static void ElementsNeedNotMatchTheStride()
    {
        using var args = new ComputeBuffer(1, 20, ComputeBufferType.DrawIndirect);
        args.SetData(new uint[] { 6, 1, 0, 0, 0 });
        var back = new uint[5];
        args.GetData(back);
        Expect.Sequence(new uint[] { 6, 1, 0, 0, 0 }, back, "five 4 byte elements fill a buffer of one 20 byte element");
        using var buffer = new ComputeBuffer(4, 4);
        buffer.SetData(new long[] { 0x0000000200000001L, 0x0000000400000003L });
        Expect.Sequence(new[] { 1, 2, 3, 4 }, Get(buffer), "8 byte elements fill the buffer as their bytes");
        buffer.SetData(new byte[] { 9, 0, 0, 0 }, 0, 4, 4);
        var bytes = new byte[16];
        buffer.GetData(bytes);
        Expect.Equal<byte>(9, bytes[4], "a byte offset counts bytes of the array's own element size");
        var wide = new long[2];
        buffer.GetData(wide, 0, 1, 1);
        Expect.Equal(0x0000000400000003L, wide[0], "an offset in 8 byte elements lands on byte 8");
    }

    private static void ReleaseAndShape()
    {
        var buffer = new ComputeBuffer(4, 4);
        buffer.SetData(new[] { 1, 2, 3, 4 });
        Expect.That(buffer.IsValid(), "a new buffer is valid");
        buffer.Release();
        buffer.Release();
        buffer.Dispose();
        Expect.That(!buffer.IsValid(), "a released buffer is not valid");
        Expect.That(buffer.count == 4 && buffer.stride == 4, "the shape survives Release");
        Expect.Throws<ObjectDisposedException>(() => buffer.SetData(new int[4]), "SetData after Release");
        Expect.Throws<ObjectDisposedException>(() => buffer.GetData(new int[4]), "GetData after Release");
        var odd = new ComputeBuffer(4, 6);
        Expect.Throws<ArgumentException>(() => odd.SetData(new byte[0]), "a stride that is not a multiple of 4");
        var huge = new ComputeBuffer(int.MaxValue, 1024);
        Expect.Throws<ArgumentException>(() => huge.GetData(new int[0]), "a buffer over the size limit");
    }
}
