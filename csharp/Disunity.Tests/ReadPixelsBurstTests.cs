using System.Text.Json;
using Disunity.Hosting;
using Disunity.Native;
using UnityEngine;
using static GraphicsTestSupport;

internal static unsafe partial class ReadPixelsTests
{
    private static float[] _pattern = [];

    private static void AnswerPattern(ulong world, ulong request, uint width, uint height)
    {
        Ensure(_pattern.Length == width * height * 4, "readback matches the preallocated synthetic RT region");
        fixed (float* pixels = _pattern)
            DisunityHost.ThrowIfError(NativeBindings.disunity_render_texture_pixels_write(world, request, pixels, (uint)_pattern.Length));
    }

    [ManagedTest("texture-bulk-parity", Library = LibraryUse.Before, TypedGraphics = true, Early = true)]
    public static void RunBulkParity()
    {
        DisunityHost.LoadWorld();
        try { BulkCodecParity(); }
        finally { Unregister(); RenderTexture.active = null; DisunityHost.UnloadWorld(); }
    }

    private static void BulkCodecParity()
    {
        Begin(Mode.Pattern);
        try
        {
            TextureBulkTests.ReadbackParity((input, target, width, height) =>
            {
                _pattern = input;
                RenderTexture.active = new RenderTexture(width, height, 0);
                target.ReadPixels(new Rect(0, 0, width, height), 1, 1, false);
            });
        }
        finally { _pattern = []; }
    }

    private static Color Pattern(int x, int y) => new((x % 17 + 0.5f) / 255f, (y % 23 + 0.5f) / 255f, -0.25f, 1.25f);

    private static void PreparePattern(int size)
    {
        _pattern = new float[size * size * 4];
        for (var y = 0; y < size; y++)
            for (var x = 0; x < size; x++)
            {
                var color = Pattern(x, y);
                var at = (y * size + x) * 4;
                (_pattern[at], _pattern[at + 1], _pattern[at + 2], _pattern[at + 3]) = (color.r, color.g, color.b, color.a);
            }
    }

    private static void CheckPattern(Color[] colors, int size, TextureFormat format)
    {
        for (var y = 0; y < size; y++)
            for (var x = 0; x < size; x++)
            {
                var raw = Pattern(x, y);
                var expected = format == TextureFormat.RGBA32
                    ? new Color(MathF.Round(raw.r * 255f) / 255f, MathF.Round(raw.g * 255f) / 255f, 0, 1)
                    : new Color((float)(Half)raw.r, (float)(Half)raw.g, (float)(Half)raw.b, (float)(Half)raw.a);
                if (!expected.Equals(colors[y * size + x]))
                    throw new InvalidOperationException($"{format} ({x}, {y}): expected {expected}, got {colors[y * size + x]}");
            }
    }

    internal static Dictionary<string, (long Calls, long Value)> Observe(Action action)
    {
        var original = Console.Error;
        using var output = new StringWriter();
        Console.SetError(output);
        try
        {
            UpdateTiming.Begin(0);
            try { action(); }
            finally { UpdateTiming.End(); }
        }
        finally { Console.SetError(original); }
        var counts = new Dictionary<string, (long, long)>();
        using var lines = new StringReader(output.ToString());
        while (lines.ReadLine() is { } line)
        {
            using var row = JsonDocument.Parse(line);
            var data = row.RootElement;
            if (data.TryGetProperty("calls", out var calls))
                counts.Add(data.GetProperty("name").GetString()!, (calls.GetInt64(), data.GetProperty("value").GetInt64()));
        }
        return counts;
    }

    private static void BurstReadbackCosts()
    {
        var failures = new List<string>();
        try
        {
            BurstRegion(2048, TextureFormat.RGBA32, false, failures);
            BurstRegion(512, TextureFormat.RGBAHalf, true, failures);
        }
        finally { _pattern = []; }
        Ensure(failures.Count == 0, string.Join(Environment.NewLine, failures));
    }

    private static void BurstRegion(int size, TextureFormat format, bool mipChain, List<string> failures)
    {
        Begin(Mode.Pattern);
        PreparePattern(size);
        RenderTexture.active = new RenderTexture(size, size, 0);
        var target = new Texture2D(size, size, format, mipChain);
        var rect = new Rect(0, 0, size, size);
        var updates = target.updateCount;
        var first = Observe(() => target.ReadPixels(rect, 0, 0, recalculateMipMaps: !mipChain));
        CheckReadCosts(first, $"{size} first read", failures);
        CheckPattern(target.GetPixels(), size, format);
        _ = target.RendererIdentity;
        var colors = target.GetPixels();
        target.SetPixels(colors);
        var apply = Observe(() => target.Apply(updateMipmaps: !mipChain));
        Count(failures, $"{size} unchanged Apply: native bytes", apply.GetValueOrDefault("uploaded_bytes").Value, 0);
        Count(failures, $"{size} Apply: mip regenerations", apply.GetValueOrDefault("texture_mip_regenerations").Value, 0);
        var second = Observe(() => target.ReadPixels(rect, 0, 0, recalculateMipMaps: false));
        CheckReadCosts(second, $"{size} second read", failures);
        CheckPattern(target.GetPixels(), size, format);
        Ensure(target.isReadable && target.updateCount == updates + 1, "only Apply counts an update; pixels stay readable");
        CheckChangedApply(target, mipChain, failures);
    }

    private static void CheckChangedApply(Texture2D target, bool mipChain, List<string> failures)
    {
        target.SetPixel(0, 0, Color.magenta);
        var expected = target.GetRawTextureData();
        var apply = Observe(() => target.Apply(updateMipmaps: false, makeNoLongerReadable: true));
        Count(failures, $"{target.width} changed Apply: native bytes", apply.GetValueOrDefault("uploaded_bytes").Value, expected.Length);
        Count(failures, $"{target.width} changed Apply: mip regenerations", apply.GetValueOrDefault("texture_mip_regenerations").Value, 0);
        Ensure(!target.isReadable, "Apply can drop readability");
        if (mipChain) Ensure(expected.AsSpan(target.width * target.height * 8).IndexOfAnyExcept((byte)0) < 0, "disabled mips stay untouched");
    }

    private static void CheckReadCosts(Dictionary<string, (long Calls, long Value)> counts, string label, List<string> failures)
    {
        Count(failures, $"{label}: full-size managed arrays", counts.GetValueOrDefault("readback_array_allocations").Value, 0);
        var passes = counts.GetValueOrDefault("texture_read_pixels_conversion_store").Calls + counts.GetValueOrDefault("readback_color_copy_bytes").Calls;
        Count(failures, $"{label}: conversion passes", passes, 1);
        Count(failures, $"{label}: mip regenerations", counts.GetValueOrDefault("texture_mip_regenerations").Value, 0);
    }

    private static void Count(List<string> failures, string label, long actual, long expected)
    {
        var result = $"{label}: {actual} (expected {expected})";
        Console.WriteLine(result);
        if (actual != expected) failures.Add(result);
    }
}
