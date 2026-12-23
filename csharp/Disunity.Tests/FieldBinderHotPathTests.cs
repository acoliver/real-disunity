using System.Text.Json;
using Disunity.Hosting;
using UnityEngine;

internal static class FieldBinderHotPathTests
{
    private sealed class BulkData : ScriptableObject
    {
        public List<int> numbers = [];
        public List<Entry> entries = [];
    }

    [Serializable]
    private sealed class Entry
    {
        public int count = -1;
        public bool enabled = false;
    }

    private sealed class NestedData : ScriptableObject
    {
        public List<Group> groups = [];
    }

    [Serializable]
    private sealed class Group
    {
        public Entry[] entries = [];
    }

    [ManagedTest("field-binder-allocation", Library = LibraryUse.Before, InFullRun = true, Order = 99)]
    public static void Allocation()
    {
        const int numberCount = 10_000, entryCount = 1_000;
        // The original binder allocated about 245 bytes per element on this plan.
        const int budget = 82;
        using var plan = JsonDocument.Parse($$"""
            {"numbers":[{{string.Join(',', Enumerable.Repeat("\"7\"", numberCount))}}],
             "entries":[{{string.Join(',', Enumerable.Repeat("""{"count":"5","enabled":"1"}""", entryCount))}}]}
            """);
        var binder = new FieldBinder(UnexpectedReference);
        binder.Bind(new BulkData(), plan.RootElement, "bulk asset");
        var target = new BulkData();
        var before = GC.GetAllocatedBytesForCurrentThread();
        binder.Bind(target, plan.RootElement, "bulk asset");
        var bytes = GC.GetAllocatedBytesForCurrentThread() - before;

        Expect.That(target.numbers.Count == numberCount && target.numbers.All(n => n == 7), "all numbers were bound");
        Expect.That(target.entries.Count == entryCount && target.entries.All(e => e is { count: 5, enabled: true }),
            "all nested entries were bound");
        var perElement = (double)bytes / (numberCount + entryCount);
        var measured = FormattableString.Invariant($"FieldBinder allocated {bytes} bytes ({perElement:F2} bytes/element)");
        Console.WriteLine(measured);
        Expect.That(perElement < budget, $"{measured}; expected under {budget} bytes/element");
    }

    [ManagedTest("field-binder-error-path", Library = LibraryUse.Before, InFullRun = true, Order = 99)]
    public static void ErrorPath()
    {
        using var plan = JsonDocument.Parse("""
            {"groups":[{}, {"entries":[{}, {}, {"enabled":"bad"}]}]}
            """);
        try
        {
            new FieldBinder(UnexpectedReference).Bind(new NestedData(), plan.RootElement, "nested asset");
            throw new InvalidOperationException("an invalid nested field loaded");
        }
        catch (SceneLoadException error)
        {
            const string expected = "nested asset.groups[1].entries[2].enabled: cannot read bad as Boolean: FormatException: bad";
            Expect.That(error.Message == expected, $"expected the full path, got: {error.Message}");
            Expect.That(error.InnerException is FormatException, "the original failure stays on the exception");
            Console.WriteLine($"PASS: {error.Message}");
        }
    }

    private static object UnexpectedReference(JsonProperty property, Type type) =>
        throw new InvalidOperationException($"unexpected reference {property.Name}");
}
