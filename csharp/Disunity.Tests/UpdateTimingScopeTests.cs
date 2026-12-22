using Disunity.Hosting;

/// <summary>The opt-in managed timing scopes. A profiled Old World update opens one for every engine API call and
/// script message (thousands per frame), so naming a scope must not build a new string each time: that cost
/// lands inside the numbers being measured.</summary>
internal static class UpdateTimingScopeTests
{
    [ManagedTest("update-timing-scopes", Library = LibraryUse.Before, InFullRun = true, Order = 100)]
    public static void Run()
    {
        var counts = ReadPixelsTests.Observe(RepeatedScopes);
        Expect.That(counts.TryGetValue("api|GetComponent", out var api) && api.Calls == 1200, "API scopes keep their name and count");
        Expect.That(counts.TryGetValue("dispatch|Pigeon|Update", out var update) && update.Calls == 1200, "message scopes keep their name and count");
        Expect.That(counts.TryGetValue("dispatch|Pigeon|LateUpdate", out var late) && late.Calls == 1, "a different message is its own scope");
        Console.WriteLine("PASS: repeated timing scopes allocate nothing and keep their names and counts");
    }

    private static void RepeatedScopes()
    {
        // Warm the names, the totals and the runtime's own first-call work, so only per-scope cost is left.
        for (var i = 0; i < 200; i++) Open();
        using (UpdateTiming.Dispatch(typeof(Pigeon), 5)) { }
        var before = GC.GetAllocatedBytesForCurrentThread();
        for (var i = 0; i < 1000; i++) Open();
        var allocated = GC.GetAllocatedBytesForCurrentThread() - before;
        // A string per scope costs at least 32 bytes, so 2000 scopes would allocate 64000 bytes or more.
        Expect.That(allocated < 1024, $"1000 repeated API and message scopes allocated {allocated} bytes");
    }

    private static void Open()
    {
        using (UpdateTiming.Api("GetComponent")) { }
        using (UpdateTiming.Dispatch(typeof(Pigeon), 4)) { }
    }

    private sealed class Pigeon;
}
