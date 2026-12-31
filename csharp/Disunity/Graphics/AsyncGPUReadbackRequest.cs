using System.Runtime.InteropServices;
using Unity.Collections;
using Unity.Collections.LowLevel.Unsafe;

namespace UnityEngine.Rendering;

/// <summary>
/// A request made with <see cref="AsyncGPUReadback"/>. A default value, which no call made, is done and failed (the engine's
/// choice). A buffer request is as wide as its bytes and one high.
/// </summary>
public struct AsyncGPUReadbackRequest
{
    private readonly AsyncReadback? _readback;

    internal AsyncGPUReadbackRequest(AsyncReadback readback) => _readback = readback;

    public readonly bool done => _readback?.Done ?? true;
    public readonly bool hasError => _readback?.HasError ?? true;
    public readonly int layerCount => _readback is null ? 0 : 1;
    /// <summary>The bytes of one layer, 0 until the request is done or when it failed.</summary>
    public readonly int layerDataSize => done && !hasError ? _readback!.Data.Length : 0;
    public readonly int width => _readback?.Width ?? 0;
    public readonly int height => _readback?.Height ?? 0;
    public readonly int depth => _readback is null ? 0 : 1;

    /// <summary>Completes the request if its bytes have arrived. It never waits for the GPU.</summary>
    public readonly void Update() => _readback?.Update();

    /// <summary>Completes the request now, waiting for the GPU if needed, and runs its callback.</summary>
    public readonly void WaitForCompletion() => _readback?.Wait();

    /// <summary>A view of the bytes, bottom row first. It is valid while the request is held, and disposing it frees nothing. A
    /// request that is not done or failed throws <see cref="InvalidOperationException"/>.</summary>
    public readonly unsafe NativeArray<T> GetData<T>(int layer = 0) where T : struct
    {
        var data = (_readback ?? throw new InvalidOperationException("AsyncGPUReadbackRequest.GetData: no call made this request")).Data;
        if (layer != 0) throw new ArgumentOutOfRangeException(nameof(layer), layer, "AsyncGPUReadbackRequest.GetData: the request has one layer");
        var start = System.Runtime.CompilerServices.Unsafe.AsPointer(ref MemoryMarshal.GetArrayDataReference(data));
        return NativeArrayUnsafeUtility.ConvertExistingDataToNativeArray<T>(start, data.Length / UnsafeUtility.SizeOf<T>(), Allocator.None);
    }
}
