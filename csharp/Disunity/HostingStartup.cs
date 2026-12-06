using System.Diagnostics;
using System.Globalization;

namespace Disunity.Hosting;

/// <summary>Monotonic duration formatting shared by the built-player bridge and loaders.</summary>
internal static class HostingStartup
{
    internal static void Report(string stage, TimeSpan elapsed) =>
        Console.Error.WriteLine($"[startup] {stage} {elapsed.TotalMilliseconds.ToString("F3", CultureInfo.InvariantCulture)} ms");

    internal static void Report(string stage, long start) => Report(stage, Stopwatch.GetElapsedTime(start));
}
