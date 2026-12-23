using System.IO.Compression;
using System.Reflection;
using System.Runtime.Loader;
using System.Security.Cryptography;
using Disunity.Hosting;

internal static class CompressionReadTests
{
    private delegate int Read<in T>(T stream, byte[] buffer, int offset, int count);
    private enum Format { Gzip, Deflate, Zlib }
    private const string BinaryFormatterSwitch = "System.Runtime.Serialization.EnableUnsafeBinaryFormatterSerialization";
    private const int PayloadSize = 3 * 1024 * 1024;

    [ManagedTest("CompressionReadTests.Run", Library = LibraryUse.Before, InFullRun = true, Order = 67)]

    public static void Run()
    {
        var image = CompressionReadAssembly.Build();
        var rewrite = PlayerCallbackRewriter.Rewrite(image);
        var context = new AssemblyLoadContext("compression-reads", isCollectible: true);
        try
        {
            using var stream = new MemoryStream(rewrite.Image ?? image);
            var player = context.LoadFromStream(stream).GetType("Game.Reads", throwOnError: true)!;
            RunCases(player, image);
        }
        finally { context.Unload(); }
    }

    private static void RunCases(Type player, byte[] image)
    {
        var data = Payload(PayloadSize, seed: 42);
        (string Name, Action Test)[] cases =
        [
            ("GZipStream array", () => ReadAll(Reader<GZipStream>(player, "Gzip"), Format.Gzip, data)),
            ("Stream array with gzip", () => ReadAll(Reader<Stream>(player, "Stream"), Format.Gzip, data)),
            ("DeflateStream array", () => ReadAll(Reader<DeflateStream>(player, "Deflate"), Format.Deflate, data)),
            ("GZipStream Span", () => ReadAll(Reader<GZipStream>(player, "Span"), Format.Gzip, data)),
            ("ZLibStream array", () => ReadAll(Reader<ZLibStream>(player, "Zlib"), Format.Zlib, data)),
            ("nonvirtual GZipStream array", () => ReadAll(Reader<GZipStream>(player, "DirectGzip"), Format.Gzip, data)),
            ("player-derived GZipStream member", () => DerivedGzip(player, data)),
            ("non-compression partial read", () => NonCompression(player, data)),
            ("nonvirtual base dispatch", () => DirectBase(player, data)),
            ("compressed early EOF", () => EarlyEof(player, data.AsSpan(0, 16384).ToArray())),
            ("concatenated BinaryFormatter streams", () => Replay(player)),
            ("player cache rebuild and log", () => Cache(image, data)),
            ("unresolvable Read site names assembly and method", Unresolvable),
        ];
        var failures = new List<Exception>();
        foreach (var (name, test) in cases)
        {
            try { test(); Console.WriteLine($"PASS: compression reads: {name}"); }
            catch (Exception error)
            {
                Console.Error.WriteLine($"FAIL: compression reads: {name}: {error.GetType().Name}: {error.Message}");
                failures.Add(error);
            }
        }
        if (failures.Count != 0) throw new AggregateException("Player compression read tests failed", failures);
    }

    private static Read<T> Reader<T>(Type player, string name) => player.GetMethod(name)!.CreateDelegate<Read<T>>();

    private static void ReadAll<T>(Read<T> read, Format format, byte[] data) where T : Stream
    {
        using var input = Compress(format, data);
        using var stream = (T)Wrap(format, input, CompressionMode.Decompress);
        var output = new byte[data.Length + 12];
        var count = read(stream, output, 5, data.Length);
        Require(count == data.Length, $"one Read returned {count} of {data.Length} bytes");
        Require(data.AsSpan().SequenceEqual(output.AsSpan(5, count)), "Read did not reproduce the payload at the requested offset");
        Require(output.AsSpan(0, 5).IndexOfAnyExcept((byte)0) < 0 && output.AsSpan(5 + count).IndexOfAnyExcept((byte)0) < 0,
            "Read wrote outside the requested buffer range");
    }

    private static void DerivedGzip(Type player, byte[] data)
    {
        using var input = Compress(Format.Gzip, data);
        using var gzip = (Stream)Activator.CreateInstance(player.Assembly.GetType("Game.DerivedGzip")!, input)!;
        var output = new byte[data.Length];
        var count = (int)player.GetMethod("DerivedGzip")!.Invoke(null, [gzip, output, 0, output.Length])!;
        Require(count == data.Length, $"one Read returned {count} of {data.Length} bytes");
        Require(data.AsSpan().SequenceEqual(output), "the player-derived gzip Read did not reproduce the payload");
    }

    private static void Unresolvable()
    {
        try { PlayerCallbackRewriter.Rewrite(CompressionReadAssembly.BuildUnresolvable()); }
        catch (InvalidOperationException error)
        {
            Require(error.Message.Contains(CompressionReadAssembly.AssemblyName) && error.Message.Contains("Game.Reads::UnresolvableRead"),
                $"failed rewrite did not identify the assembly and method: {error.Message}");
            return;
        }
        throw new InvalidOperationException("the rewrite silently skipped a Read site it could not resolve");
    }

    private static void NonCompression(Type player, byte[] data)
    {
        using var stream = new SevenByteStream(data);
        var output = new byte[32];
        var read = Reader<Stream>(player, "Stream");
        Require(read(stream, output, 0, output.Length) == 7 && stream.Position == 7, "non-compression Read must perform one read of 7 bytes");
        Require(data.AsSpan(0, 7).SequenceEqual(output.AsSpan(0, 7)), "the short read did not copy the original bytes");
    }

    private static void DirectBase(Type player, byte[] data)
    {
        using var stream = new SevenByteStream(data);
        var output = new byte[32];
        var read = Reader<MemoryStream>(player, "DirectMemory");
        Require(read(stream, output, 0, output.Length) == output.Length, "nonvirtual Read must bypass the 7-byte override");
        Require(data.AsSpan(0, output.Length).SequenceEqual(output), "the direct read did not copy the original bytes");
    }

    private static void EarlyEof(Type player, byte[] data)
    {
        using var input = Compress(Format.Gzip, data);
        using var stream = new GZipStream(input, CompressionMode.Decompress);
        var output = new byte[data.Length * 2];
        var read = Reader<GZipStream>(player, "Gzip");
        var count = read(stream, output, 0, output.Length);
        Require(count == data.Length, $"the stream ends at {data.Length} bytes, first Read returned {count}");
        Require(data.AsSpan().SequenceEqual(output.AsSpan(0, count)), "the early EOF read did not copy the original bytes");
        Require(read(stream, output, 0, output.Length) == 0, "Read at EOF must return 0");
    }

    private static void Replay(Type player)
    {
        AppContext.TryGetSwitch(BinaryFormatterSwitch, out var previous);
        AppContext.SetSwitch(BinaryFormatterSwitch, true);
        try
        {
            var formatter = CompressionReadAssembly.Formatter;
            var serialize = formatter.GetMethod("Serialize", [typeof(Stream), typeof(object)])!
                .CreateDelegate<Action<Stream, object>>(Activator.CreateInstance(formatter));
            var expected = Enumerable.Range(0, 4).Select(i => new Sentinel(i, Payload(768 * 1024, i))).ToArray();
            using var raw = new MemoryStream();
            foreach (var item in expected) serialize(raw, item);
            using var input = Compress(Format.Gzip, raw.ToArray());
            using var gzip = new GZipStream(input, CompressionMode.Decompress);
            var replay = player.GetMethod("Replay")!.CreateDelegate<Func<GZipStream, int, int, object[]>>();
            var actual = replay(gzip, (int)raw.Length, expected.Length);
            Require(actual.Length == expected.Length, $"expected {expected.Length} objects, got {actual.Length}");
            for (var i = 0; i < expected.Length; i++)
                Require(actual[i] is Sentinel item && item.Id == i && item.Data.AsSpan().SequenceEqual(expected[i].Data), $"wrong sentinel at index {i}");
        }
        finally { AppContext.SetSwitch(BinaryFormatterSwitch, previous); }
    }

    private static void Cache(byte[] image, byte[] data)
    {
        var root = Directory.CreateTempSubdirectory("compression-reads");
        var context = new AssemblyLoadContext("compression-cache", isCollectible: true);
        try
        {
            var name = CompressionReadAssembly.AssemblyName;
            var file = name + ".dll";
            var cache = Path.Combine(root.FullName, "cache");
            var log = new List<string>();
            File.WriteAllBytes(Path.Combine(root.FullName, file), image);
            var hash = Convert.ToHexString(SHA256.HashData(image)).ToLowerInvariant();
            var stale = Directory.CreateDirectory(Path.Combine(cache, "r2", hash)).FullName;
            File.WriteAllBytes(Path.Combine(stale, file), image);
            var players = new PlayerAssemblies(root.FullName, typeof(DisunityHost).Assembly, [name], callbackCache: cache, log: log.Add);
            players.Attach(context);
            var assembly = context.LoadFromAssemblyName(new AssemblyName(name));
            Require(assembly.Location != Path.Combine(stale, file) && assembly.Location.StartsWith(cache + Path.DirectorySeparatorChar),
                $"expected rebuilt cache image, loaded {assembly.Location}");
            Require(log.SequenceEqual([$"compression reads fill: {name} (9 sites)"]), "expected one compression rewrite line, got: " + string.Join(" | ", log));
            ReadAll(Reader<GZipStream>(assembly.GetType("Game.Reads")!, "Gzip"), Format.Gzip, data);
        }
        finally { context.Unload(); root.Delete(recursive: true); }
    }

    private static void Require(bool condition, string failure)
    {
        if (!condition) throw new InvalidOperationException(failure);
    }

    private static byte[] Payload(int length, int seed)
    {
        var data = new byte[length];
        new Random(seed).NextBytes(data);
        return data;
    }

    private static MemoryStream Compress(Format format, byte[] data)
    {
        var memory = new MemoryStream();
        using (var compressor = Wrap(format, memory, CompressionMode.Compress)) compressor.Write(data);
        memory.Position = 0;
        return memory;
    }

    private static Stream Wrap(Format format, Stream stream, CompressionMode mode) => format switch
    {
        Format.Gzip => new GZipStream(stream, mode, leaveOpen: true),
        Format.Deflate => new DeflateStream(stream, mode, leaveOpen: true),
        Format.Zlib => new ZLibStream(stream, mode, leaveOpen: true),
        _ => throw new ArgumentOutOfRangeException(nameof(format)),
    };

    private sealed class SevenByteStream(byte[] source) : MemoryStream(source)
    {
        public override int Read(byte[] buffer, int offset, int count) => base.Read(buffer, offset, Math.Min(count, 7));
    }

    [Serializable]
    private sealed record Sentinel(int Id, byte[] Data);
}
