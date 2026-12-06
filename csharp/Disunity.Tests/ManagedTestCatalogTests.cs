using System.Text.Json;

internal static class ManagedTestCatalogTests
{
    private sealed record FixtureEntry(string Entry, string Arguments);
    private sealed record CliForm(string[] Arguments, JsonElement Selects, string? Library);
    private sealed record Fixture(FixtureEntry[] FullRun, CliForm[] CliForms);

    public static void Run()
    {
        var path = Path.Combine(AppContext.BaseDirectory, "managed-test-order.json");
        var fixture = JsonSerializer.Deserialize<Fixture>(File.ReadAllText(path),
            new JsonSerializerOptions { PropertyNameCaseInsensitive = true })
            ?? throw new InvalidOperationException("managed test fixture is empty");
        AssertFullRun(fixture.FullRun);
        AssertCliForms(fixture.CliForms);
    }

    private static void AssertFullRun(FixtureEntry[] expected)
    {
        var actual = ManagedTestCatalog.Discover()
            .Where(test => test.Metadata.InFullRun)
            .Select(test => test.EntryName)
            .ToArray();
        if (!actual.SequenceEqual(expected.Select(entry => entry.Entry), StringComparer.Ordinal))
        {
            throw new InvalidOperationException(
                $"managed full-run catalog differs from fixture: expected {expected.Length} entries, found {actual.Length}; first actual entries: {string.Join(", ", actual.Take(8))}");
        }
    }

    private static void AssertCliForms(CliForm[] forms)
    {
        var expected = new[]
        {
            "<library>", "<library> object-liveness", "<library> shadow-casters",
            "graphics-snapshot-sections", "compression-reads", "screen-identity",
            "player-scene-sprites <library>", "<library> brg-split-visibility",
            "<library> camera-registry", "<library> render-object-roster"
        };
        var actual = forms.Select(form => string.Join(' ', form.Arguments)).ToArray();
        if (!actual.SequenceEqual(expected, StringComparer.Ordinal))
        {
            throw new InvalidOperationException("managed test CLI forms differ from the checked-in contract");
        }
        if (forms.Count(form => form.Library == "none") != 3)
        {
            throw new InvalidOperationException("the three library-free CLI forms changed");
        }
    }
}
