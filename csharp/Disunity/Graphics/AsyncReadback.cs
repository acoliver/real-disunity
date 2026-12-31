using System.Runtime.CompilerServices;
using System.Runtime.ExceptionServices;
using System.Runtime.InteropServices;
using Disunity.Hosting;

namespace UnityEngine.Rendering;

/// <summary>The state behind an <see cref="AsyncGPUReadbackRequest"/>. A frame's render collects the open requests' bytes at its
/// end, before the host takes the frame's work, and the next frame's render completes them before its pipeline runs.</summary>
internal sealed class AsyncReadback
{
    private static readonly List<AsyncReadback> Open = [];
    // The requests of the last completion stay referenced for one more frame, so a view a callback kept that long is still valid.
    private static AsyncReadback[] _completed = [];

    private readonly Action<AsyncGPUReadbackRequest>? _callback;
    private readonly TextureFormat _format;
    private ulong _request;
    private bool _collected;
    private byte[]? _data;
    private ExceptionDispatchInfo? _failure;

    private AsyncReadback(int width, int height, TextureFormat format, Action<AsyncGPUReadbackRequest>? callback) =>
        (Width, Height, _format, _callback) = (width, height, format, callback);

    internal int Width { get; }
    internal int Height { get; }
    internal bool Done { get; private set; }
    internal bool HasError => Done && _data is null;
    internal byte[] Data => Done && _data is { } data
        ? data
        : throw new InvalidOperationException($"AsyncGPUReadbackRequest.GetData: the request {(Done ? "failed" : "is not done")}");

    internal static AsyncReadback OfTexture(Texture source, TextureFormat format, Action<AsyncGPUReadbackRequest>? callback)
    {
        var readback = new AsyncReadback(source.width, source.height, format, callback);
        switch (source)
        {
            case RenderTexture { dimension: TextureDimension.Tex2D } target:
                readback._request = WorldGraphics.RecordReadPixels(target.WorldId, 0, 0, (uint)target.width, (uint)target.height);
                break;
            case Texture2D { isReadable: true } texture when TexelFormats.HasCodec(texture.format):
                readback.Encode(texture.GetPixels());
                break;
            default:
                throw AsyncGPUReadback.Unsupported($"the {source.dimension} {source.GetType().Name} '{source.name}' cannot be read back yet");
        }
        Open.Add(readback);
        return readback;
    }

    internal static AsyncReadback OfBuffer(int size, int offset, Action<byte[]> read, Action<AsyncGPUReadbackRequest>? callback)
    {
        ArgumentOutOfRangeException.ThrowIfNegative(size);
        ArgumentOutOfRangeException.ThrowIfNegative(offset);
        var data = GC.AllocateUninitializedArray<byte>(size, pinned: true);
        read(data);
        var readback = new AsyncReadback(size, 1, TextureFormat.R8, callback) { _data = data };
        Open.Add(readback);
        return readback;
    }

    /// <summary>Flushes once if a request still waits for the GPU, and takes the answers.</summary>
    internal static void Collect()
    {
        if (Open.Exists(readback => readback._request != 0)) WorldCompute.Flush();
        foreach (var readback in Open)
        {
            readback.Take();
            readback._collected = true;
        }
    }

    /// <summary>Completes the requests an earlier frame collected.</summary>
    internal static void Deliver()
    {
        _completed = [];
        if (Open.Count == 0) return;
        _completed = Open.FindAll(readback => readback._collected).ToArray();
        foreach (var readback in _completed) readback.Finish();
    }

    internal static void CompleteAll()
    {
        Collect();
        foreach (var readback in Open.ToArray()) readback.Finish();
    }

    /// <summary>Fails the requests of a world that is going away, without calling back into its scripts.</summary>
    internal static void Reset()
    {
        foreach (var readback in Open) (readback._data, readback.Done) = (null, true);
        Open.Clear();
        _completed = [];
    }

    internal void Update()
    {
        if (!Done && _request == 0) Finish();
    }

    internal void Wait()
    {
        if (Done) return;
        Collect();
        Finish();
    }

    private void Finish()
    {
        if (Done) return;
        Done = true;
        Open.Remove(this);
        try { _callback?.Invoke(new AsyncGPUReadbackRequest(this)); }
        catch (Exception error) when (DisunityHost.IsGameException(error)) { DisunityHost.ReportScriptException(error, null); }
    }

    private void Encode(ReadOnlySpan<Color> colors)
    {
        var data = GC.AllocateUninitializedArray<byte>(checked(colors.Length * TexelFormats.BytesPerPixel(_format)), pinned: true);
        TexelFormats.BulkEncoder(_format)(colors, data);
        _data = data;
    }

    private unsafe void Take()
    {
        if (_request == 0) return;
        var request = _request;
        _request = 0;
        var handle = GCHandle.Alloc(this);
        try { WorldGraphics.TakePixels(request, &Receive, (void*)GCHandle.ToIntPtr(handle)); }
        finally { handle.Free(); }
        _failure?.Throw();
    }

    [UnmanagedCallersOnly(CallConvs = [typeof(CallConvCdecl)])]
    private static unsafe void Receive(void* context, float* rgba, uint count)
    {
        var readback = (AsyncReadback)GCHandle.FromIntPtr((nint)context).Target!;
        try { readback.Encode(MemoryMarshal.Cast<float, Color>(new ReadOnlySpan<float>(rgba, checked((int)count)))); }
        catch (Exception error) { readback._failure = ExceptionDispatchInfo.Capture(error); }
    }
}
