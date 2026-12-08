using System.Runtime.InteropServices;

namespace UnityEngine;

public sealed partial class Texture2D
{
    private readonly record struct PixelBlock(int X, int Y, int Width, int Height)
    {
        internal int Offset(int row, int pitch) => (Y + row) * pitch + X;
    }

    private void MarkPixelsChanged() => (_pixelsDirty, _mipsDirty) = (true, true);

    private void ReplaceBytes(ReadOnlySpan<byte> source, Span<byte> destination)
    {
        if (!CanOverwritePixels && source.SequenceEqual(destination)) return;
        PreservePendingBase();
        source.CopyTo(destination);
        MarkPixelsChanged();
    }

    private void ReadColorBlock(PixelBlock block, int level, Span<Color> colors)
    {
        if (colors.IsEmpty) return;
        var pitch = LevelWidth(level);
        var size = TexelFormats.BytesPerPixel(_format);
        var bytes = LevelBytes(level);
        for (var row = 0; row < block.Height; row++)
        {
            var source = bytes.Slice(block.Offset(row, pitch) * size, block.Width * size);
            var target = colors.Slice(row * block.Width, block.Width);
            if (_format == TextureFormat.RGBAFloat && BitConverter.IsLittleEndian)
                source.CopyTo(MemoryMarshal.AsBytes(target));
            else
                for (var x = 0; x < target.Length; x++)
                    target[x] = TexelFormats.Read(_format, source.Slice(x * size, size));
        }
    }

    private void WriteColorBlock(PixelBlock block, int level, ReadOnlySpan<Color> colors)
    {
        if (block.Width == 0 || block.Height == 0) return;
        ObserveMip(level);
        var pitch = LevelWidth(level);
        var size = TexelFormats.BytesPerPixel(_format);
        var bytes = LevelBytes(level);
        var encode = TexelFormats.BulkEncoder(_format);
        if (block.Width == pitch)
        {
            var count = block.Width * block.Height;
            WriteColorRun(colors[..count], bytes.Slice(block.Offset(0, pitch) * size, count * size), encode, size);
            return;
        }
        for (var row = 0; row < block.Height; row++)
            WriteColorRun(colors.Slice(row * block.Width, block.Width), bytes.Slice(block.Offset(row, pitch) * size, block.Width * size), encode, size);
    }

    private bool CanOverwritePixels => _pixelsDirty && (_mipsDirty || _mipCount <= 1);

    private void WriteColorRun(ReadOnlySpan<Color> colors, Span<byte> target, TexelFormats.Encoder encode, int size)
    {
        if (!CanOverwritePixels)
        {
            // Preserve the published bytes and any pending mip source until we see a change.
            const int chunk = 64;
            Span<byte> scratch = stackalloc byte[chunk * size];
            while (!CanOverwritePixels && !colors.IsEmpty)
            {
                var count = Math.Min(chunk, colors.Length);
                var encoded = scratch[..(count * size)];
                encode(colors[..count], encoded);
                ReplaceBytes(encoded, target[..encoded.Length]);
                colors = colors[count..];
                target = target[encoded.Length..];
            }
        }
        if (!colors.IsEmpty) encode(colors, target);
    }
}
