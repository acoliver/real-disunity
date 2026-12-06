using System.Reflection;

[Flags]
internal enum LibraryUse
{
    None = 0,
    Before = 1,
    After = 2
}

[AttributeUsage(AttributeTargets.Method, AllowMultiple = false)]
internal sealed class ManagedTestAttribute(string name) : Attribute
{
    public string Name { get; } = name;
    public LibraryUse Library { get; init; }
    public bool InFullRun { get; init; }
    public int Order { get; init; }
}

internal sealed record ManagedTest(MethodInfo EntryPoint, ManagedTestAttribute Metadata)
{
    public string EntryName => $"{EntryPoint.DeclaringType!.Name}.{EntryPoint.Name}";
}

internal static class ManagedTestCatalog
{
    public static IReadOnlyList<ManagedTest> Discover(Assembly? assembly = null)
    {
        assembly ??= Assembly.GetExecutingAssembly();
        var tests = assembly.GetTypes()
            .SelectMany(type => type.GetMethods(BindingFlags.Public | BindingFlags.NonPublic | BindingFlags.Static))
            .Select(method => (Method: method, Metadata: method.GetCustomAttribute<ManagedTestAttribute>()))
            .Where(entry => entry.Metadata is not null)
            .Select(entry => new ManagedTest(entry.Method, entry.Metadata!))
            .ToArray();
        var duplicates = tests.GroupBy(test => test.Metadata.Name, StringComparer.Ordinal)
            .Where(group => group.Count() > 1)
            .Select(group => group.Key)
            .Order(StringComparer.Ordinal)
            .ToArray();
        if (duplicates.Length > 0)
        {
            throw new InvalidOperationException($"duplicate managed test names: {string.Join(", ", duplicates)}");
        }
        return tests.OrderBy(test => test.Metadata.Order).ThenBy(test => test.Metadata.Name, StringComparer.Ordinal).ToArray();
    }
}
