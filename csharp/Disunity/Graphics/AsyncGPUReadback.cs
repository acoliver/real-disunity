using Disunity.Hosting;
using UnityEngine.Experimental.Rendering;

namespace UnityEngine.Rendering;

/// <summary>
/// Requests to read textures and buffers back. A request takes the contents as they are at the call, completes in the next
/// frame's <see cref="Disunity.Hosting.DisunityHost.RenderFrame"/>, and calls its callback once unless its world is reset. The render texture reads of a frame
/// share one GPU flush at its end, which waits for the GPU. One recorded between frames fails, as the next advance drops its work. Only mip 0 of a 2D texture can be read; other forms throw <see cref="NotSupportedException"/>.
/// </summary>
public static class AsyncGPUReadback
{
    public static AsyncGPUReadbackRequest Request(Texture src, int mipIndex = 0, Action<AsyncGPUReadbackRequest>? callback = null)
    {
        ArgumentNullException.ThrowIfNull(src);
        return Request(src, mipIndex, src is Texture2D texture ? texture.format : GraphicsFormatUtility.GetTextureFormat(src.graphicsFormat), callback);
    }

    public static AsyncGPUReadbackRequest Request(Texture src, int mipIndex, GraphicsFormat dstFormat, Action<AsyncGPUReadbackRequest>? callback = null) =>
        Request(src, mipIndex, GraphicsFormatUtility.GetTextureFormat(dstFormat), callback);

    public static AsyncGPUReadbackRequest Request(Texture src, int mipIndex, TextureFormat dstFormat, Action<AsyncGPUReadbackRequest>? callback = null)
    {
        DisunityHost.RequireMainThread("AsyncGPUReadback.Request");
        ArgumentNullException.ThrowIfNull(src);
        if (mipIndex != 0) throw Unsupported($"mip {mipIndex} is not supported yet; only mip 0 is");
        if (!TexelFormats.HasCodec(dstFormat)) throw Unsupported($"the destination format {dstFormat} is not supported");
        return new(AsyncReadback.OfTexture(src, dstFormat, callback));
    }

    public static AsyncGPUReadbackRequest Request(ComputeBuffer src, Action<AsyncGPUReadbackRequest>? callback = null)
    {
        ArgumentNullException.ThrowIfNull(src);
        return Request(src, checked(src.count * src.stride), 0, callback);
    }

    /// <summary>Reads <paramref name="size"/> bytes from byte <paramref name="offset"/>.</summary>
    public static AsyncGPUReadbackRequest Request(ComputeBuffer src, int size, int offset, Action<AsyncGPUReadbackRequest>? callback = null)
    {
        DisunityHost.RequireMainThread("AsyncGPUReadback.Request");
        ArgumentNullException.ThrowIfNull(src);
        AsyncReadback.ValidateBufferRange(size, offset, (long)src.count * src.stride, src.IsValid());
        return new(AsyncReadback.OfBuffer(size, offset, data =>
        {
            if (src.BoundToKernel && !WorldCompute.FlushForReadback()) throw new InvalidOperationException("the GPU flush failed");
            src.ReadBytesForAsync(offset, data);
        }, callback));
    }

    public static AsyncGPUReadbackRequest Request(GraphicsBuffer src, Action<AsyncGPUReadbackRequest>? callback = null)
    {
        ArgumentNullException.ThrowIfNull(src);
        return Request(src, checked(src.count * src.stride), 0, callback);
    }

    /// <summary>Reads <paramref name="size"/> bytes from byte <paramref name="offset"/>.</summary>
    public static AsyncGPUReadbackRequest Request(GraphicsBuffer src, int size, int offset, Action<AsyncGPUReadbackRequest>? callback = null)
    {
        DisunityHost.RequireMainThread("AsyncGPUReadback.Request");
        ArgumentNullException.ThrowIfNull(src);
        AsyncReadback.ValidateBufferRange(size, offset, (long)src.count * src.stride, src.IsValid());
        return new(AsyncReadback.OfBuffer(size, offset, data => src.ReadBytesForAsync(offset, data), callback));
    }

    /// <summary>Completes every open request now and runs the callbacks.</summary>
    public static void WaitAllRequests() => AsyncReadback.CompleteAll();

    internal static NotSupportedException Unsupported(string reason) => new($"AsyncGPUReadback.Request: {reason}");
}
