using System.Text.Json;

internal static class ManagedTestCatalogTests
{
    private sealed record FixtureEntry(string Entry, string Arguments);
    private sealed record CliForm(string[] Arguments, JsonElement Selects, string? Library, string? Name);
    private sealed record Fixture(FixtureEntry[] FullRun, CliForm[] CliForms, string[] Prelude);

    [ManagedTest("--verify-managed-test-catalog", Library = LibraryUse.None, Early = true)]
    public static void Run()
    {
        var path = Path.Combine(Path.GetDirectoryName(typeof(ManagedTestCatalogTests).Assembly.Location)!, "managed-test-order.json");
        var fixture = JsonSerializer.Deserialize<Fixture>(File.ReadAllText(path),
            new JsonSerializerOptions { PropertyNameCaseInsensitive = true })
            ?? throw new InvalidOperationException("managed test fixture is empty");
        AssertPrelude(fixture.Prelude);
        AssertFullRun(fixture.FullRun);
        AssertCliForms(fixture.CliForms);
        AssertDuplicateNamesFailClearly();
    }

    private static void AssertPrelude(string[] expected)
    {
        var actual = ManagedTestCatalog.Discover()
            .Where(test => test.Metadata.Prelude)
            .OrderBy(test => test.Metadata.Order)
            .Select(test => test.EntryName)
            .ToArray();
        if (!actual.SequenceEqual(expected, StringComparer.Ordinal))
        {
            throw new InvalidOperationException("managed prelude order differs from the fixture");
        }
    }

    private static void AssertFullRun(FixtureEntry[] expected)
    {
        var actual = ManagedTestCatalog.Discover()
            .Where(test => test.Metadata.InFullRun)
            .ToArray();
        if (!actual.Select(test => test.EntryName)
            .SequenceEqual(expected.Select(entry => entry.Entry), StringComparer.Ordinal))
        {
            throw new InvalidOperationException(
                $"managed full-run catalog differs from fixture: expected {expected.Length} entries, found {actual.Length}; first actual entries: {string.Join(", ", actual.Take(8).Select(test => test.EntryName))}");
        }
        for (var index = 0; index < expected.Length; index++)
        {
            var parameterCount = actual[index].EntryPoint.GetParameters().Length;
            var expectedParameterCount = expected[index].Arguments.Length == 0 ? 0 : 1;
            if (parameterCount != expectedParameterCount || actual[index].Metadata.Library != LibraryUse.Before)
            {
                throw new InvalidOperationException($"managed full-run invocation contract changed for '{expected[index].Entry}'");
            }
        }
    }

    private static void AssertCliForms(CliForm[] forms)
    {
        var expected = new[]
        {
            "<library>", "<library> object-liveness", "<library> shadow-casters", "<library> native-texture-holdings",
            "compression-reads", "screen-identity",
            "player-scene-sprites <library>", "<library> brg-split-visibility",
            "<library> camera-registry", "<library> render-object-roster", "<library> canvas-raycast-inputs",
            "<library> rect-flush-work", "<library> lifecycle-teardown"
        };
        var actual = forms.Select(form => string.Join(' ', form.Arguments)).ToArray();
        if (!actual.SequenceEqual(expected, StringComparer.Ordinal))
        {
            throw new InvalidOperationException("managed test CLI forms differ from the checked-in contract");
        }
        if (forms.Count(form => form.Library == "none") != 2)
        {
            throw new InvalidOperationException("the two library-free CLI forms changed");
        }
        var registered = ManagedTestCatalog.Discover().ToDictionary(test => test.Metadata.Name);
        foreach (var form in forms.Skip(1))
        {
            var names = form.Selects.EnumerateArray().Select(item => item.GetString()!).ToArray();
            var test = registered[form.Name!];
            if (!test.Metadata.Members.SequenceEqual(names, StringComparer.Ordinal))
            {
                throw new InvalidOperationException($"managed route members changed for '{form.Name}'");
            }
            var expectedLibrary = form.Library switch
            {
                "before" => LibraryUse.Before,
                "after" => LibraryUse.After,
                "none" => LibraryUse.None,
                _ => throw new InvalidOperationException($"unknown library contract '{form.Library}'")
            };
            var expectedEarly = form.Name is "object-liveness" or "shadow-casters";
            var selection = ManagedTestCatalog.ResolveArguments(form.Arguments, expectedEarly);
            var expectedLibraryArgument = form.Library == "none" ? null : "<library>";
            if (test.Metadata.Library != expectedLibrary || test.Metadata.Early != expectedEarly
                || selection?.Test.Metadata.Name != form.Name
                || selection?.Library != expectedLibraryArgument)
            {
                throw new InvalidOperationException($"managed test route metadata changed for '{form.Name}'");
            }
        }
    }

    private static void AssertDuplicateNamesFailClearly()
    {
        var entryPoint = typeof(ManagedTestCatalogTests).GetMethod(nameof(Run))!;
        var duplicate = new ManagedTestAttribute("duplicate");
        var tests = new[]
        {
            new ManagedTest(entryPoint, duplicate),
            new ManagedTest(entryPoint, duplicate)
        };
        try
        {
            ManagedTestCatalog.ValidateUniqueNames(tests);
        }
        catch (InvalidOperationException exception) when (exception.Message.Contains("duplicate managed test names: duplicate", StringComparison.Ordinal))
        {
            return;
        }
        throw new InvalidOperationException("duplicate managed test names must fail with their name");
    }
}
