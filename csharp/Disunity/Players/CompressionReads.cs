using System.IO.Compression;

namespace Disunity.Hosting;

/// <summary>Restores Mono's synchronous compression reads for rewritten player call sites.</summary>
public static class CompressionReads
{
    public delegate int ArrayRead(byte[] buffer, int offset, int count);
    public delegate int SpanRead(Span<byte> buffer);

    public static int Read(Stream stream, byte[] buffer, int offset, int count) =>
        ReadWithTarget(stream, buffer, offset, count, null);

    public static int Read(Stream stream, Span<byte> buffer) => ReadWithTarget(stream, buffer, null);

    // A bound target preserves explicit base calls and independently declared Read methods on Stream subclasses.
    public static int ReadWithTarget(Stream stream, byte[] buffer, int offset, int count, ArrayRead? target)
    {
        // Always make the first call, even for zero bytes, so the original Read still validates the arguments and stream.
        int read = target is null ? stream.Read(buffer, offset, count) : target(buffer, offset, count);
        if (read == 0 || read == count || !Fills(stream)) return read;
        int filled = read;
        while (filled < count)
        {
            read = target is null ? stream.Read(buffer, offset + filled, count - filled) : target(buffer, offset + filled, count - filled);
            if (read == 0) break;
            filled += read;
        }
        return filled;
    }

    public static int ReadWithTarget(Stream stream, Span<byte> buffer, SpanRead? target)
    {
        int read = target is null ? stream.Read(buffer) : target(buffer);
        if (read == 0 || read == buffer.Length || !Fills(stream)) return read;
        int filled = read;
        while (filled < buffer.Length)
        {
            read = target is null ? stream.Read(buffer[filled..]) : target(buffer[filled..]);
            if (read == 0) break;
            filled += read;
        }
        return filled;
    }

    private static bool Fills(Stream stream) => stream is DeflateStream or GZipStream or ZLibStream;
}
