using UnityEngine;
using static GraphicsTestSupport;

internal static unsafe partial class ReadPixelsTests
{
    private static void LazyMipCosts()
    {
        var failures = new List<string>();
        try
        {
            LazyMipRegion(2048, failures);
            LazyMipRegion(512, failures);
            PendingMipObservations();
        }
        finally { _pattern = []; }
        Ensure(failures.Count == 0, string.Join(Environment.NewLine, failures));
    }

    private static void LazyMipRegion(int size, List<string> failures)
    {
        Begin(Mode.Pattern);
        PreparePattern(size);
        RenderTexture.active = new RenderTexture(size, size, 0);
        var target = new Texture2D(size, size, TextureFormat.RGBA32, true);
        var rect = new Rect(0, 0, size, size);
        long chainBytes = (long)(size * size - 1) / 3 * 4;
        var levels = target.mipmapCount - 1;
        var writes = Observe(() =>
        {
            target.ReadPixels(rect, 0, 0);
            var colors = target.GetPixels();
            colors[0] = new Color(3 / 255f, 141 / 255f, 1, 1);
            target.SetPixels(colors);
            target.Apply(true);
            target.Apply(true);
        });
        CheckMipWork(writes, $"{size} overwritten before observation", 0, 0, failures);
        var observed = Observe(() => CheckMipChain(target));
        CheckMipWork(observed, $"{size} lower-mip CPU observation", levels, chainBytes, failures);
        var repeated = Observe(() =>
        {
            target.Apply(true);
            _ = target.GetPixels(1);
            _ = target.GetPixels(levels);
            _ = target.RendererIdentity;
            target.Apply(true);
        });
        CheckMipWork(repeated, $"{size} unchanged Apply, reads and publication", 0, 0, failures);
    }

    private static void CheckMipWork(Dictionary<string, (long Calls, long Value)> counts, string label, int levels,
        long outputBytes, List<string> failures)
    {
        var passes = counts.GetValueOrDefault("texture_read_pixels_mips").Calls + counts.GetValueOrDefault("texture_apply_mips").Calls;
        Count(failures, $"{label}: chain passes", passes, levels == 0 ? 0 : 1);
        Count(failures, $"{label}: levels filtered", counts.GetValueOrDefault("texture_mip_regenerations").Value, levels);
        Count(failures, $"{label}: bytes written", counts.GetValueOrDefault("texture_mip_bytes_written").Value, outputBytes);
        Count(failures, $"{label}: bytes read", counts.GetValueOrDefault("texture_mip_bytes_read").Value, outputBytes * 4);
    }

    private static void CheckMipChain(Texture2D texture)
    {
        var size = texture.width;
        var expected = texture.GetPixels();
        for (var level = 1; level < texture.mipmapCount; level++)
        {
            expected = ReferenceBox(expected, size);
            size /= 2;
            var actual = texture.GetPixels(level);
            Ensure(actual.AsSpan().SequenceEqual(expected), $"{texture.width}: exact box-filter values for mip {level}");
        }
    }

    private static Color[] ReferenceBox(Color[] source, int side)
    {
        var width = side / 2;
        var expected = new Color[width * width];
        for (var y = 0; y < width; y++)
            for (var x = 0; x < width; x++)
            {
                var at = y * 2 * side + x * 2;
                var sum = (source[at] + source[at + 1] + source[at + side] + source[at + side + 1]) * 0.25f;
                expected[y * width + x] = new Color(RoundByte(sum.r), RoundByte(sum.g), RoundByte(sum.b), RoundByte(sum.a));
            }
        return expected;
    }

    private static float RoundByte(float value) => MathF.Round(value * 255f) / 255f;

    private static void PendingMipObservations()
    {
        var texture = new Texture2D(4, 2, TextureFormat.RGBA32, true);
        texture.SetPixels(Enumerable.Repeat(Color.red, 8).ToArray());
        texture.Apply(true);
        texture.SetPixels(Enumerable.Repeat(Color.blue, 8).ToArray());
        texture.Apply(false);
        var last = texture.GetPixelData<Color32>(2);
        Ensure(last[0].Equals(new Color32(255, 0, 0, 255)), "Apply(false) preserves the last requested chain after a base edit");
        texture.Apply(true);
        Ensure(last[0].Equals(new Color32(0, 0, 255, 255)), "an escaped lower view observes a new chain without another API call");
        texture.SetPixel(0, 0, Color.green, 1);
        Ensure(texture.GetPixel(0, 0, 1).Equals(Color.green), "an explicit lower mip edit follows the previous mip request");
    }
}
