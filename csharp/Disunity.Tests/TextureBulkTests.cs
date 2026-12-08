using System.Runtime.InteropServices;
using UnityEngine;

internal static class TextureBulkTests
{
    internal static void ReadbackParity(Action<float[], Texture2D, int, int> readback)
    {
        const int width = 19, height = 7;
        float[] edges = [0, 1, MathF.BitDecrement(0.5f), 0.5f, MathF.BitIncrement(0.5f),
            float.NaN, -0.25f, 1.25f, float.PositiveInfinity, float.NegativeInfinity, -0f, float.MaxValue];
        var input = Enumerable.Range(0, width * height).Select(i => new Color(
            edges[i % edges.Length], (i % 256 + 0.5f) / 255f, edges[i * 5 % edges.Length],
            edges[(i + 2) % edges.Length])).ToArray();
        foreach (var format in Enum.GetValues<TextureFormat>().Distinct().Where(TexelFormats.HasCodec))
        {
            var target = new Texture2D(width + 2, height + 2, format, false);
            var expected = EncodeOracle(input, target, width, height);
            target.SetPixels(1, 1, width, height, input);
            Expect.That(expected.AsSpan().SequenceEqual(target.GetRawTextureData()), $"{format} SetPixels byte parity");
            CheckDecode(target, expected, width, height);
            target = new Texture2D(width + 2, height + 2, format, false);
            readback(MemoryMarshal.Cast<Color, float>(input).ToArray(), target, width, height);
            Expect.That(expected.AsSpan().SequenceEqual(target.GetRawTextureData()), $"{format} ReadPixels byte parity");
        }
        Console.WriteLine("PASS: every color codec matches the per-texel oracle for odd, offset blocks and edge values");
    }

    private static byte[] EncodeOracle(Color[] input, Texture2D target, int width, int height)
    {
        var size = TexelFormats.BytesPerPixel(target.format);
        var expected = (byte[])target.GetRawTextureData().Clone();
        for (var y = 0; y < height; y++)
            for (var x = 0; x < width; x++)
                TexelFormats.Write(target.format, expected.AsSpan(((y + 1) * target.width + x + 1) * size, size), input[y * width + x]);
        return expected;
    }

    private static void CheckDecode(Texture2D target, byte[] bytes, int width, int height)
    {
        var size = TexelFormats.BytesPerPixel(target.format);
        var oracle = new Color[target.width * target.height];
        for (var i = 0; i < oracle.Length; i++) oracle[i] = TexelFormats.Read(target.format, bytes.AsSpan(i * size, size));
        var inside = Enumerable.Range(1, height).SelectMany(y => oracle.AsSpan(y * target.width + 1, width).ToArray()).ToArray();
        var actual = target.GetPixels(1, 1, width, height);
        Expect.That(MemoryMarshal.AsBytes(inside.AsSpan()).SequenceEqual(MemoryMarshal.AsBytes(actual.AsSpan())), $"{target.format} GetPixels bit parity");
        Expect.That(!ReferenceEquals(actual, target.GetPixels(1, 1, width, height)), "GetPixels returns a fresh array");
        Expect.Sequence(oracle.Select(c => (Color32)c), target.GetPixels32(), $"{target.format} GetPixels32 byte parity");
    }

    [ManagedTest("texture-bulk-allocation", Early = true)]
    public static void Allocation()
    {
        const int width = 513, height = 19;
        var target = new Texture2D(width, height, TextureFormat.RGBA32, false);
        var input = new Color[width * height];
        CheckAllocation(() => target.SetPixels(input), 0, "SetPixels");
        CheckAllocation(() => GC.KeepAlive(target.GetPixels()), input.Length * 16, "GetPixels");
        CheckAllocation(() => GC.KeepAlive(target.GetPixels32()), input.Length * 4, "GetPixels32");
    }

    internal static void CheckAllocation(Action action, int payload, string name)
    {
        action();
        var before = GC.GetAllocatedBytesForCurrentThread();
        action();
        var allocated = GC.GetAllocatedBytesForCurrentThread() - before;
        Console.WriteLine($"{name}: allocated {allocated} bytes for {payload} bytes of result");
        Expect.That(allocated <= payload + 1024, $"{name}: allocated {allocated} bytes for {payload} bytes of result (intermediate array)");
    }
}
