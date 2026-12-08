using System.Runtime.InteropServices;

namespace UnityEngine;

/// <summary>Mip chain layout and regeneration shared by the textures that keep their pixels in managed memory.</summary>
internal static partial class TexelFormats
{
    /// <summary>The byte offset of each of <paramref name="levels"/> mip levels of a chain, level 0 first, and then the
    /// chain's total size. A zero width or height has no texels, so every offset is 0.</summary>
    internal static long[] ChainOffsets(TextureFormat format, int width, int height, int levels)
    {
        var offsets = new long[levels + 1];
        if (width == 0 || height == 0) return offsets;
        for (var level = 0; level < levels; level++)
            offsets[level + 1] = offsets[level] + LevelSize(format, Math.Max(1, width >> level), Math.Max(1, height >> level));
        return offsets;
    }

    /// <summary>Fills <paramref name="target"/>, a level of <paramref name="width"/> x <paramref name="height"/>, with the average
    /// of the 2x2 texels of the level above it, <paramref name="source"/>, clamping at that level's edge.</summary>
    internal static void Downsample(TextureFormat format, ReadOnlySpan<byte> source, int sourceWidth, int sourceHeight, Span<byte> target, int width, int height)
    {
        var channels = format switch
        {
            TextureFormat.Alpha8 or TextureFormat.R8 => 1,
            TextureFormat.RG16 => 2,
            TextureFormat.RGB24 => 3,
            TextureFormat.RGBA32 or TextureFormat.ARGB32 or TextureFormat.BGRA32 => 4,
            _ => 0,
        };
        if (channels > 0)
        {
            DownsampleBytes(source, target, (sourceWidth, sourceHeight), (width, height), channels);
            return;
        }
        if (format == TextureFormat.RGBAFloat && BitConverter.IsLittleEndian)
        {
            DownsampleFloats(MemoryMarshal.Cast<byte, Color>(source), MemoryMarshal.Cast<byte, Color>(target),
                (sourceWidth, sourceHeight), (width, height));
            return;
        }
        var bytes = BytesPerPixel(format);
        for (var y = 0; y < height; y++)
            for (var x = 0; x < width; x++)
            {
                var sum = Texel(format, source, 2 * x, 2 * y, sourceWidth, sourceHeight) + Texel(format, source, 2 * x + 1, 2 * y, sourceWidth, sourceHeight)
                    + Texel(format, source, 2 * x, 2 * y + 1, sourceWidth, sourceHeight) + Texel(format, source, 2 * x + 1, 2 * y + 1, sourceWidth, sourceHeight);
                Write(format, target.Slice((y * width + x) * bytes, bytes), sum * 0.25f);
            }
    }

    private static void DownsampleBytes(ReadOnlySpan<byte> source, Span<byte> target, (int Width, int Height) input,
        (int Width, int Height) output, int channels)
    {
        var stride = input.Width * channels;
        var outputStride = output.Width * channels;
        var right = input.Width == 1 ? 0 : channels;
        for (var y = 0; y < output.Height; y++)
        {
            var bottom = source.Slice(y * 2 * stride, stride);
            var top = input.Height == 1 ? bottom : source.Slice((y * 2 + 1) * stride, stride);
            var row = target.Slice(y * outputStride, outputStride);
            for (var x = 0; x < outputStride; x += channels)
                for (var c = 0; c < channels; c++)
                {
                    var i = x * 2 + c;
                    row[x + c] = AverageBytes(bottom[i], bottom[i + right], top[i], top[i + right]);
                }
        }
    }

    private static byte AverageBytes(byte a, byte b, byte c, byte d)
    {
        var sum = a + b + c + d;
        // Away from a half the integer result is exact. At a half, reproducing the codec's
        // float additions in their original order preserves ties that float error perturbs.
        if ((sum & 3) == 2) return ToUnorm8((Unorm8(a) + Unorm8(b) + Unorm8(c) + Unorm8(d)) * 0.25f);
        return (byte)((sum + 2) >> 2);
    }

    private static void DownsampleFloats(ReadOnlySpan<Color> source, Span<Color> target,
        (int Width, int Height) input, (int Width, int Height) output)
    {
        var right = input.Width == 1 ? 0 : 1;
        for (var y = 0; y < output.Height; y++)
        {
            var bottom = source.Slice(y * 2 * input.Width, input.Width);
            var top = input.Height == 1 ? bottom : source.Slice((y * 2 + 1) * input.Width, input.Width);
            var row = target.Slice(y * output.Width, output.Width);
            for (var x = 0; x < row.Length; x++)
            {
                var i = x * 2;
                row[x] = (bottom[i] + bottom[i + right] + top[i] + top[i + right]) * 0.25f;
            }
        }
    }

    private static Color Texel(TextureFormat format, ReadOnlySpan<byte> level, int x, int y, int width, int height)
    {
        var bytes = BytesPerPixel(format);
        return Read(format, level.Slice((Math.Min(y, height - 1) * width + Math.Min(x, width - 1)) * bytes, bytes));
    }
}
