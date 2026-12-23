using System.Reflection;
using System.Runtime.ExceptionServices;
using Disunity.Hosting;

internal enum LibraryUse
{
    None,
    Before,
    After
}

[AttributeUsage(AttributeTargets.Method, AllowMultiple = false)]
internal sealed class ManagedTestAttribute(string name) : Attribute
{
    public string Name { get; } = name;
    public LibraryUse Library { get; init; }
    public bool InFullRun { get; init; }
    public bool Early { get; init; }
    public bool Prelude { get; init; }
    public bool TypedGraphics { get; init; }
    public int Order { get; init; }
    public string[] Members { get; init; } = [];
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
        ValidateUniqueNames(tests);
        ValidateEntryPoints(tests);
        return tests.OrderBy(test => test.Metadata.Order)
            .ThenBy(test => test.Metadata.Name, StringComparer.Ordinal).ToArray();
    }

    public static void RunPrelude()
    {
        foreach (var test in Discover().Where(test => test.Metadata.Prelude)
            .OrderBy(test => test.Metadata.Order))
        {
            Invoke(test, null);
        }
    }

    public static void RunFull(string library)
    {
        DisunityHost.ConfigureNativeLibrary(library);
        if (!GraphicsProbe.IsHosted)
        {
            AbiRevisionTests.RunAgainstNative();
            LifecycleTests.Run(library);
            Console.WriteLine("PASS: shared-library managed ABI and lifecycle");
            GraphicsTestHost.Launch(null);
            return;
        }

        var tests = Discover().Where(test => test.Metadata.InFullRun).ToArray();
        Expect.That(tests.Length > 0, "the full managed test catalog is nonempty");
        foreach (var test in tests)
        {
            Invoke(test, library);
        }
        Console.WriteLine($"PASS: full managed catalog completed ({tests.Length} entries)");
    }

    public static bool TryRunArguments(string[] arguments, bool early)
    {
        var selection = ResolveArguments(arguments, early);
        if (selection is null)
        {
            return false;
        }
        RunNamed(selection.Value.Test, selection.Value.Library);
        return true;
    }

    internal static (ManagedTest Test, string? Library)? ResolveArguments(string[] arguments, bool early)
    {
        var tests = Discover().Where(test => test.Metadata.Early == early).ToArray();
        if (arguments is [var name])
        {
            var test = tests.SingleOrDefault(candidate => candidate.Metadata.Name == name
                && candidate.Metadata.Library == LibraryUse.None);
            return test is null ? null : (test, null);
        }
        if (arguments is [var library, var beforeName])
        {
            var test = tests.SingleOrDefault(candidate => candidate.Metadata.Name == beforeName
                && candidate.Metadata.Library == LibraryUse.Before);
            if (test is not null)
            {
                return (test, library);
            }
        }
        if (arguments is [var afterName, var afterLibrary])
        {
            var test = tests.SingleOrDefault(candidate => candidate.Metadata.Name == afterName
                && candidate.Metadata.Library == LibraryUse.After);
            if (test is not null)
            {
                return (test, afterLibrary);
            }
        }
        return null;
    }

    private static void RunNamed(ManagedTest test, string? library)
    {
        if (test.Metadata.TypedGraphics && !GraphicsProbe.IsHosted)
        {
            if (!File.Exists(library))
                throw new FileNotFoundException("explicit native library path required", library);
            GraphicsTestHost.Launch(test.Metadata.Name);
            return;
        }

        if (library is not null)
        {
            DisunityHost.ConfigureNativeLibrary(library);
        }
        Invoke(test, library);
        if (test.Metadata.TypedGraphics)
            Console.WriteLine($"PASS: typed managed selector {test.Metadata.Name} completed");
    }

    private static void Invoke(ManagedTest test, string? library)
    {
        var parameters = test.EntryPoint.GetParameters();
        var arguments = parameters.Length == 0 ? null : new object?[] { library };
        try
        {
            test.EntryPoint.Invoke(null, arguments);
        }
        catch (TargetInvocationException exception) when (exception.InnerException is not null)
        {
            ExceptionDispatchInfo.Capture(exception.InnerException).Throw();
            throw;
        }
        finally
        {
            GraphicsProbe.ThrowFlushFailure();
        }
    }

    internal static void ValidateUniqueNames(IEnumerable<ManagedTest> tests)
    {
        var duplicates = tests.GroupBy(test => test.Metadata.Name, StringComparer.Ordinal)
            .Where(group => group.Count() > 1)
            .Select(group => group.Key)
            .Order(StringComparer.Ordinal)
            .ToArray();
        if (duplicates.Length > 0)
        {
            throw new InvalidOperationException($"duplicate managed test names: {string.Join(", ", duplicates)}");
        }
    }

    private static void ValidateEntryPoints(IEnumerable<ManagedTest> tests)
    {
        var invalid = tests.Where(IsInvalidEntryPoint)
            .Select(test => test.EntryName)
            .ToArray();
        if (invalid.Length > 0)
        {
            throw new InvalidOperationException($"invalid managed test entry points: {string.Join(", ", invalid)}");
        }
    }

    private static bool IsInvalidEntryPoint(ManagedTest test)
    {
        var parameters = test.EntryPoint.GetParameters();
        return test.EntryPoint.ReturnType != typeof(void)
            || parameters.Length > 1
            || parameters.Length == 1 && parameters[0].ParameterType != typeof(string);
    }
}
