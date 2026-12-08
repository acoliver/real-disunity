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
        if (!(_pixelsDirty && (_mipsDirty || _mipCount <= 1)) && source.SequenceEqual(destination)) return;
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
        for (var row = 0; row < block.Height; row++)
        {
            var target = bytes.Slice(block.Offset(row, pitch) * size, block.Width * size);
            var source = colors.Slice(row * block.Width, block.Width);
            if (_format == TextureFormat.RGBAFloat && BitConverter.IsLittleEndian)
                ReplaceBytes(MemoryMarshal.AsBytes(source), target);
            else
                WriteColorRow(source, target, size);
        }
    }

    private void WriteColorRow(ReadOnlySpan<Color> colors, Span<byte> target, int size)
    {
        Span<byte> encoded = stackalloc byte[size];
        var x = 0;
        // Compare only until the first changed texel. A clean texture can keep its published copy.
        for (; x < colors.Length && !(_pixelsDirty && (_mipsDirty || _mipCount <= 1)); x++)
        {
            TexelFormats.Write(_format, encoded, colors[x]);
            ReplaceBytes(encoded, target.Slice(x * size, size));
        }
        for (; x < colors.Length; x++)
            TexelFormats.Write(_format, target.Slice(x * size, size), colors[x]);
    }
}
