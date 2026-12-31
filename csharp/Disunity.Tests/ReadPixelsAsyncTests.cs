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
        AScriptsRequestSurvivesTheNextAdvance();
        WaitingCompletesARequestOnce();
        AReadWithoutAnAnswerFails();
        AThrowingCallbackDoesNotStopTheNext();
        ATexture2DIsEncodedInTheFormatAsked();
        BuffersKeepTheirContentsAtTheCall();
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
        Throws<ArgumentException>(() => AsyncGPUReadback.Request(compute, 16, 4), "a range past the end of the buffer");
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
