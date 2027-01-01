using System.Runtime.InteropServices;
using Disunity.Hosting;
using UnityEngine;
using UnityEngine.Rendering;
using static GraphicsTestSupport;

/// <summary>AsyncGPUReadback against the test host of the ReadPixels tests, whose answers name the texel they came from.</summary>
internal static unsafe partial class ReadPixelsTests
{
    private static void AsyncReadbacks()
    {
        ATextureRequestCompletesInTheNextFrame();
        FlushHappensOnlyAtFrameEndCollection();
        AScriptsRequestSurvivesTheNextAdvance();
        WaitingCompletesARequestOnce();
        AReadWithoutAnAnswerFails();
        AThrowingCallbackDoesNotStopTheNext();
        ATexture2DIsEncodedInTheFormatAsked();
        BuffersKeepTheirContentsAtTheCall();
        AWaitDoesNotCollectUnrelatedRequests();
        BufferRangesAreValidatedBeforeAllocation();
        BufferRequestsSurviveReleaseAndUseByteRanges();
        GetDataRejectsManagedReferences();
        GetDataViewsOutliveAllCompletionPaths();
        ReadbackOperationsRequireTheMainThread();
        ResetFailsOldRequestsWithoutCallingBack();
        UnsupportedReadbacksAreRefused();
        Console.WriteLine("PASS: AsyncGPUReadback reads textures and buffers, completes each request once in a later frame, and fails a read without an answer");
    }

    private static void ATextureRequestCompletesInTheNextFrame()
    {
        Begin(Mode.Answer);
        var source = new RenderTexture(4, 3, 0);
        var calls = 0;
        byte[] bytes = [];
        var request = AsyncGPUReadback.Request(source, 0, TextureFormat.RGBA32, answer =>
        {
            calls++;
            bytes = answer.GetData<byte>().ToArray();
        });
        var other = AsyncGPUReadback.Request(source, 0, TextureFormat.RGBAFloat);
        Ensure(!request.done && !request.hasError && Requests.Count == 0, "the call records the read and flushes nothing");
        Throws<InvalidOperationException>(() => request.GetData<byte>(), "the data of an open request", "not done");
        DisunityHost.RenderFrame();
        Ensure(Requests.Count == 2 && Requests[0] == (source.WorldId, 0, 0, 4, 3), $"the frame's end reads the whole texture for both requests: {Requests.Count}");
        Ensure(!request.done && calls == 0, "the request completes in a later frame");
        DisunityHost.RenderFrame();
        Ensure(request.done && !request.hasError && calls == 1, $"the next frame completes the request, callbacks: {calls}");
        Ensure(request is { width: 4, height: 3, depth: 1, layerCount: 1, layerDataSize: 48 }, "the size of the answer");
        for (var row = 0; row < 3; row++)
            for (var column = 0; column < 4; column++)
            {
                Color32 expected = Expected(column, row);
                var at = (row * 4 + column) * 4;
                Ensure(bytes[at] == expected.r && bytes[at + 1] == expected.g && bytes[at + 3] == 255, $"texel ({column}, {row}), bottom row first");
            }
        Ensure(other.done && other.GetData<Color>()[5] == Expected(1, 1), "a float read keeps the values");
        DisunityHost.RenderFrame();
        Ensure(calls == 1 && Requests.Count == 2, "a completed request is neither read nor called again");
    }

    private static void FlushHappensOnlyAtFrameEndCollection()
    {
        Begin(Mode.Answer);
        var request = AsyncGPUReadback.Request(new RenderTexture(1, 1, 0));
        Ensure(FlushCalls == 0, "requesting does not flush");
        DisunityHost.RenderFrame();
        Ensure(FlushCalls == 1 && !request.done, "the asking frame flushes once at collection");
        DisunityHost.RenderFrame();
        Ensure(FlushCalls == 1 && request.done, "delivery does not flush");
    }

    private sealed class ReadsOnce : MonoBehaviour
    {
        public RenderTexture? Source;
        public AsyncGPUReadbackRequest Answer;
        public int Calls;

        private void Update()
        {
            if (Source is null) return;
            AsyncGPUReadback.Request(Source, 0, answer => (Answer, Calls) = (answer, Calls + 1));
            Source = null;
        }
    }

    /// <summary>The world forgets unanswered reads when it advances, so the frame that records one must also collect it.</summary>
    private static void AScriptsRequestSurvivesTheNextAdvance()
    {
        Begin(Mode.Answer);
        var script = new GameObject().AddComponent<ReadsOnce>();
        script.Source = new RenderTexture(2, 2, 0);
        for (var step = 0; step < 4 && Requests.Count == 0; step++) DisunityHost.Step(0.016f);
        Ensure(Requests.Count == 1 && script.Calls == 0, "the frame of the request reads the texture");
        DisunityHost.Step(0.016f);
        Ensure(script.Calls == 1 && script.Answer is { done: true, hasError: false }, "the next step completes it with its data");
        script.gameObject.SetActive(false);
    }

    private static void WaitingCompletesARequestOnce()
    {
        Begin(Mode.Answer);
        var calls = 0;
        var request = AsyncGPUReadback.Request(new RenderTexture(2, 2, 0), 0, _ => calls++);
        request.WaitForCompletion();
        Ensure(request.done && !request.hasError && calls == 1 && Requests.Count == 1, "waiting reads and calls back before it returns");
        request.WaitForCompletion();
        DisunityHost.RenderFrame();
        DisunityHost.RenderFrame();
        Ensure(calls == 1 && Requests.Count == 1, "the callback runs once");
    }

    private static void AReadWithoutAnAnswerFails()
    {
        foreach (var mode in new[] { Mode.Silent, Mode.Fail })
        {
            Begin(mode);
            using var log = new LogRecorder();
            var failed = false;
            var request = AsyncGPUReadback.Request(new RenderTexture(2, 2, 0), 0, answer => failed = answer.hasError);
            DisunityHost.RenderFrame();
            DisunityHost.RenderFrame();
            Ensure(request.done && request.hasError && failed && request.layerDataSize == 0, $"{mode}: the request fails and still calls back");
            Throws<InvalidOperationException>(() => request.GetData<byte>(), $"{mode}: the data of a failed request", "failed");
            GraphicsProbe.Work(DisunityHost.WorldHandle);
        }
    }

    private static void AWaitDoesNotCollectUnrelatedRequests()
    {
        Begin(Mode.Answer);
        var source = new RenderTexture(2, 2, 0);
        var a = AsyncGPUReadback.Request(source);
        var b = AsyncGPUReadback.Request(source);
        b.WaitForCompletion();
        Ensure(b.done && !a.done && Requests.Count == 2, "waiting for B collects it without completing A");
        DisunityHost.RenderFrame();
        Ensure(!a.done, "A is not delivered in the frame B was waited on");
        DisunityHost.RenderFrame();
        Ensure(a.done && !a.hasError, "A is delivered after its own frame-end collection");
    }

    private static void BufferRangesAreValidatedBeforeAllocation()
    {
        Begin(Mode.Answer);
        using var compute = new ComputeBuffer(4, sizeof(int));
        using var graphics = new GraphicsBuffer(GraphicsBuffer.Target.Structured, 4, sizeof(int));
        Throws<ArgumentOutOfRangeException>(() => AsyncGPUReadback.Request(compute, int.MaxValue, 0), "compute range is checked without allocating");
        Throws<ArgumentOutOfRangeException>(() => AsyncGPUReadback.Request(graphics, int.MaxValue, 0), "graphics range is checked without allocating");
        compute.Release();
        graphics.Release();
        Throws<ObjectDisposedException>(() => AsyncGPUReadback.Request(compute, 1, 0), "released compute buffer");
        Throws<ObjectDisposedException>(() => AsyncGPUReadback.Request(graphics, 1, 0), "released graphics buffer");
    }

    private static void BufferRequestsSurviveReleaseAndUseByteRanges()
    {
        Begin(Mode.Answer);
        var compute = new ComputeBuffer(3, 8);
        compute.SetData(Enumerable.Range(0, 24).Select(value => (byte)value).ToArray());
        var computePart = AsyncGPUReadback.Request(compute, 11, 3);
        compute.Release();
        var graphics = new GraphicsBuffer(GraphicsBuffer.Target.Structured, 3, 8);
        graphics.SetData(MemoryMarshal.Cast<byte, ulong>(Enumerable.Range(32, 24).Select(value => (byte)value).ToArray()).ToArray());
        var graphicsPart = AsyncGPUReadback.Request(graphics, 11, 3);
        graphics.Release();
        DisunityHost.RenderFrame();
        DisunityHost.RenderFrame();
        Expect.Sequence(Enumerable.Range(3, 11).Select(value => (byte)value), computePart.GetData<byte>().ToArray(), "unaligned compute byte range across strides");
        Expect.Sequence(Enumerable.Range(35, 11).Select(value => (byte)value), graphicsPart.GetData<byte>().ToArray(), "unaligned graphics byte range across strides");
    }

    private struct HasReference { public string? Value; public HasReference(string? value) => Value = value; }

    private static void GetDataRejectsManagedReferences()
    {
        Begin(Mode.Answer);
        var request = AsyncGPUReadback.Request(Filled(1, 1));
        request.WaitForCompletion();
        Throws<ArgumentException>(() => request.GetData<HasReference>(), "GetData refuses managed references");
    }

    private static void GetDataViewsOutliveAllCompletionPaths()
    {
        Begin(Mode.Answer);
        (string Path, WeakReference Kept)[] completed =
        [
            ("WaitForCompletion", CompleteAndDrop(request => request.WaitForCompletion())),
            ("Update", CompleteAndDrop(request => request.Update())),
            ("WaitAllRequests", CompleteAndDrop(_ => AsyncGPUReadback.WaitAllRequests())),
        ];
        DisunityHost.RenderFrame();
        CollectGarbage();
        foreach (var (path, kept) in completed) Ensure(kept.IsAlive, $"{path}: the storage outlives the frame that completed the request");
        DisunityHost.RenderFrame();
        CollectGarbage();
        foreach (var (path, kept) in completed) Ensure(!kept.IsAlive, $"{path}: the storage is released after the next frame");

        var held = AsyncGPUReadback.Request(Filled(1, 1));
        held.WaitForCompletion();
        var view = held.GetData<byte>();
        Throws<InvalidOperationException>(() => view.Dispose(), "a borrowed view cannot be disposed");
    }

    /// <summary>Completes a request nothing else holds. The request holds its callback, so the callback's token lives as long as the storage.</summary>
    [System.Runtime.CompilerServices.MethodImpl(System.Runtime.CompilerServices.MethodImplOptions.NoInlining)]
    private static WeakReference CompleteAndDrop(Action<AsyncGPUReadbackRequest> complete)
    {
        var token = new object();
        var request = AsyncGPUReadback.Request(Filled(1, 1), 0, TextureFormat.RGBA32, _ => GC.KeepAlive(token));
        complete(request);
        Ensure(request.done, "the request completes at the call");
        Expect.Equal(4, request.GetData<byte>().Length, "bytes of one RGBA32 texel");
        return new WeakReference(token);
    }

    private static void CollectGarbage()
    {
        GC.Collect();
        GC.WaitForPendingFinalizers();
        GC.Collect();
    }

    private static void ReadbackOperationsRequireTheMainThread()
    {
        Begin(Mode.Answer);
        var source = new RenderTexture(1, 1, 0);
        Throws<InvalidOperationException>(() => Task.Run(() => AsyncGPUReadback.Request(source)).GetAwaiter().GetResult(), "request from worker thread");
        var request = AsyncGPUReadback.Request(source);
        Throws<InvalidOperationException>(() => Task.Run(request.Update).GetAwaiter().GetResult(), "update from worker thread");
        Throws<InvalidOperationException>(() => Task.Run(request.WaitForCompletion).GetAwaiter().GetResult(), "wait from worker thread");
        Throws<InvalidOperationException>(() => Task.Run(AsyncGPUReadback.WaitAllRequests).GetAwaiter().GetResult(), "wait all from worker thread");
    }

    private static void ResetFailsOldRequestsWithoutCallingBack()
    {
        Begin(Mode.Answer);
        var callbacks = 0;
        var old = AsyncGPUReadback.Request(new RenderTexture(1, 1, 0), callback: _ => callbacks++);
        DisunityHost.UnloadWorld();
        DisunityHost.LoadWorld();
        Ensure(old.done && old.hasError && callbacks == 0, "reset fails the old request without its callback");
        Begin(Mode.Answer);
        DisunityHost.RenderFrame();
        Ensure(callbacks == 0, "the old callback never runs in the next world");
    }

    private static void AThrowingCallbackDoesNotStopTheNext()
    {
        Begin(Mode.Answer);
        var source = new RenderTexture(2, 2, 0);
        var called = false;
        using var log = new LogRecorder();
        AsyncGPUReadback.Request(source, 0, _ => throw new InvalidOperationException("a readback callback that fails"));
        AsyncGPUReadback.Request(source, 0, _ => called = true);
        AsyncGPUReadback.WaitAllRequests();
        Ensure(called, "the second callback runs");
        Ensure(log.Messages.Exists(line => line.Contains("a readback callback that fails")), "the failure is logged");
    }

    private static void ATexture2DIsEncodedInTheFormatAsked()
    {
        Begin(Mode.Answer);
        var request = AsyncGPUReadback.Request(Filled(2, 2), 0, TextureFormat.RGB24);
        request.WaitForCompletion();
        Expect.Sequence(new byte[] { 255, 0, 255 }, request.GetData<byte>().ToArray().Take(3), "a magenta texel in three bytes");
        Ensure(request.layerDataSize == 12 && Requests.Count == 0, "a readable texture needs no GPU read");
    }

    private static void BuffersKeepTheirContentsAtTheCall()
    {
        Begin(Mode.Answer);
        using var compute = new ComputeBuffer(4, sizeof(int));
        compute.SetData(new[] { 1, 2, 3, 4 });
        var whole = AsyncGPUReadback.Request(compute);
        compute.SetData(new[] { 9, 9, 9, 9 });
        using var graphics = new GraphicsBuffer(GraphicsBuffer.Target.Structured, 4, sizeof(int));
        graphics.SetData(new[] { 5, 6, 7, 8 });
        var part = AsyncGPUReadback.Request(graphics, 8, 4);
        DisunityHost.RenderFrame();
        Ensure(!whole.done && !part.done, "a buffer request completes in a later frame too");
        DisunityHost.RenderFrame();
        Expect.Sequence(new[] { 1, 2, 3, 4 }, whole.GetData<int>().ToArray(), "the buffer as it was at the call");
        Expect.Sequence(new[] { 6, 7 }, part.GetData<int>().ToArray(), "eight bytes from byte four");
        Ensure(whole is { width: 16, height: 1, layerDataSize: 16 }, "a buffer answer is as wide as its bytes");
        Throws<ArgumentOutOfRangeException>(() => AsyncGPUReadback.Request(compute, 16, 4), "a range past the end of the buffer");
        Throws<ArgumentOutOfRangeException>(() => AsyncGPUReadback.Request(compute, -1, 0), "a negative size");
    }

    private static void UnsupportedReadbacksAreRefused()
    {
        Begin(Mode.Answer);
        var source = new RenderTexture(4, 4, 0);
        Throws<ArgumentNullException>(() => AsyncGPUReadback.Request((Texture)null!), "no texture");
        Throws<NotSupportedException>(() => AsyncGPUReadback.Request(source, 1), "another mip", "AsyncGPUReadback.Request", "mip 1");
        Throws<NotSupportedException>(() => AsyncGPUReadback.Request(source, 0, TextureFormat.DXT1), "a compressed destination", "DXT1");
        var cube = new RenderTexture(4, 4, 0) { dimension = TextureDimension.Cube };
        Throws<NotSupportedException>(() => AsyncGPUReadback.Request(cube, 0, TextureFormat.RGBA32), "a cube", "Cube");
        DisunityHost.RenderFrame();
        Ensure(Requests.Count == 0, "a refused request records nothing");
    }
}
