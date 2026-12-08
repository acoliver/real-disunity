using System.Runtime.CompilerServices;
using System.Runtime.InteropServices;
using System.Runtime.Intrinsics;
using System.Runtime.Intrinsics.X86;

namespace UnityEngine;

internal static partial class TexelFormats
{
    internal delegate void Encoder(ReadOnlySpan<Color> source, Span<byte> target);
    internal delegate void Decoder<T>(ReadOnlySpan<byte> source, Span<T> target);

    private readonly record struct BulkCodec(Encoder Encode, Decoder<Color> Decode, Decoder<Color32> Decode32);

    private static readonly Dictionary<TextureFormat, BulkCodec> BulkCodecs = new()
    {
        [TextureFormat.Alpha8] = Codec<Bytes<AlphaOnly>>(), [TextureFormat.R8] = Codec<Bytes<R>>(),
        [TextureFormat.RG16] = Codec<Bytes<Rg>>(), [TextureFormat.RGB24] = Codec<Bytes<Rgb>>(),
        [TextureFormat.RGBA32] = Codec<Bytes<Rgba>>() with { Encode = EncodeRgba },
        [TextureFormat.ARGB32] = Codec<Bytes<Argb>>(), [TextureFormat.BGRA32] = Codec<Bytes<Bgra>>(),
        [TextureFormat.R16] = Codec<Wide<UNorm16, R>>(), [TextureFormat.RG32] = Codec<Wide<UNorm16, Rg>>(),
        [TextureFormat.RGB48] = Codec<Wide<UNorm16, Rgb>>(), [TextureFormat.RGBA64] = Codec<Wide<UNorm16, Rgba>>(),
        [TextureFormat.RHalf] = Codec<Wide<HalfWord, R>>(), [TextureFormat.RGHalf] = Codec<Wide<HalfWord, Rg>>(),
        [TextureFormat.RGBAHalf] = Codec<Wide<HalfWord, Rgba>>(),
        [TextureFormat.RFloat] = Codec<Wide<FloatWord, R>>(), [TextureFormat.RGFloat] = Codec<Wide<FloatWord, Rg>>(),
        [TextureFormat.RGBAFloat] = Codec<Wide<FloatWord, Rgba>>() with { Encode = EncodeFloat, Decode = DecodeFloat },
        [TextureFormat.RGB565] = Codec<Packed<Rgb565>>(), [TextureFormat.RGBA4444] = Codec<Packed<Rgba4444>>(),
        [TextureFormat.ARGB4444] = Codec<Packed<Argb4444>>(),
    };

    internal static Encoder BulkEncoder(TextureFormat format) => BulkCodecs[format].Encode;
    internal static Decoder<Color> BulkDecoder(TextureFormat format) => BulkCodecs[format].Decode;
    internal static Decoder<Color32> BulkDecoder32(TextureFormat format) => BulkCodecs[format].Decode32;

    private interface IPixel
    {
        static abstract int Size { get; }
        static abstract Color Read(ref byte pixel);
        static abstract void Write(ref byte pixel, Color color);
        static abstract Color32 Read32(ref byte pixel);
    }

    private static BulkCodec Codec<T>() where T : struct, IPixel =>
        new(EncodeRow<T>, DecodeRow<T>, DecodeRow32<T>);

    private static void EncodeRow<T>(ReadOnlySpan<Color> source, Span<byte> target) where T : struct, IPixel
    {
        ref var first = ref MemoryMarshal.GetReference(target[..checked(source.Length * T.Size)]);
        for (var i = 0; i < source.Length; i++) T.Write(ref Unsafe.Add(ref first, i * T.Size), source[i]);
    }

    private static void DecodeRow<T>(ReadOnlySpan<byte> source, Span<Color> target) where T : struct, IPixel
    {
        ref var first = ref MemoryMarshal.GetReference(source[..checked(target.Length * T.Size)]);
        for (var i = 0; i < target.Length; i++) target[i] = T.Read(ref Unsafe.Add(ref first, i * T.Size));
    }

    private static void DecodeRow32<T>(ReadOnlySpan<byte> source, Span<Color32> target) where T : struct, IPixel
    {
        ref var first = ref MemoryMarshal.GetReference(source[..checked(target.Length * T.Size)]);
        for (var i = 0; i < target.Length; i++) target[i] = T.Read32(ref Unsafe.Add(ref first, i * T.Size));
    }

    private static void EncodeFloat(ReadOnlySpan<Color> source, Span<byte> target)
    {
        if (BitConverter.IsLittleEndian) MemoryMarshal.AsBytes(source).CopyTo(target);
        else EncodeRow<Wide<FloatWord, Rgba>>(source, target);
    }

    private static void DecodeFloat(ReadOnlySpan<byte> source, Span<Color> target)
    {
        if (BitConverter.IsLittleEndian) source.CopyTo(MemoryMarshal.AsBytes(target));
        else DecodeRow<Wide<FloatWord, Rgba>>(source, target);
    }

    private static void EncodeRgba(ReadOnlySpan<Color> source, Span<byte> target)
    {
        var i = 0;
        if (Sse41.IsSupported)
        {
            var vectors = MemoryMarshal.Cast<Color, Vector128<float>>(source);
            var output = MemoryMarshal.Cast<byte, Vector128<byte>>(target[..checked(source.Length * 4)]);
            for (; i <= vectors.Length - 4; i += 4)
            {
                var first = Sse2.PackSignedSaturate(Quantize(vectors[i]), Quantize(vectors[i + 1]));
                var second = Sse2.PackSignedSaturate(Quantize(vectors[i + 2]), Quantize(vectors[i + 3]));
                output[i / 4] = Sse2.PackUnsignedSaturate(first, second);
            }
        }
        if (i < source.Length) EncodeRow<Bytes<Rgba>>(source[i..], target[(i * 4)..]);
    }

    // CVTTPS2DQ gives int.MinValue for NaN and overflow, like the scalar .NET 8 x86 conversion.
    private static Vector128<int> Quantize(Vector128<float> value) => Sse2.ConvertToVector128Int32WithTruncation(
        Sse41.RoundToNearestInteger(Sse.Multiply(value, Vector128.Create(255f))));
}
