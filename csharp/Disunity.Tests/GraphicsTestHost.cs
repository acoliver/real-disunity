using System.Diagnostics;
using System.Reflection;
using System.Runtime.InteropServices;
using System.Runtime.Loader;
using Disunity.Hosting;

internal static unsafe class GraphicsTestHost
{
    internal static string? NativeArtifactDirectory { get; private set; }

    internal static void Launch(string? selector)
    {
        var root = Workspace();
        var start = new ProcessStartInfo("cargo")
        {
            WorkingDirectory = root,
            UseShellExecute = false,
            RedirectStandardOutput = true
        };
        foreach (var arg in new[] { "test", "--locked", "--manifest-path", Path.Combine(root, "Cargo.toml"),
            "-p", "worldrunner-disunity-runtime", "--test", "managed_console",
            "managed_console_entry", "--", "--exact", "--nocapture" })
        {
            start.ArgumentList.Add(arg);
        }
        // The case is scoped to this Cargo child and cannot pick a host binary.
        start.Environment["DISUNITY_MANAGED_CONSOLE_CASE"] = selector ?? "";
        using var child = Process.Start(start) ?? throw new InvalidOperationException("failed to start the Rust managed console host");
        var completed = false;
        while (child.StandardOutput.ReadLine() is { } line)
        {
            Console.WriteLine(line);
            completed |= line == "PASS: Rust typed managed console entry completed";
        }
        child.WaitForExit();
        if (child.ExitCode != 0 || !completed)
            throw new InvalidOperationException($"Rust managed console host did not complete the requested run (exit {child.ExitCode})");
    }

    private static string Workspace()
    {
        for (DirectoryInfo? directory = new(AppContext.BaseDirectory); directory is not null; directory = directory.Parent)
        {
            if (File.Exists(Path.Combine(directory.FullName, "Cargo.toml")) &&
                File.Exists(Path.Combine(directory.FullName, "crates", "disunity-runtime", "tests", "managed_console.rs")))
                return directory.FullName;
        }
        throw new InvalidOperationException("the Rust managed console host requires a Real Disunity checkout");
    }

    // The hosted entry point lives in a component load context. Synthetic player
    // contexts must still resolve the same Engine and synthetic test types.
    private static Assembly? ResolveHostedAssembly(AssemblyLoadContext context, AssemblyName name)
    {
        var engine = typeof(DisunityHost).Assembly;
        var tests = typeof(GraphicsTestHost).Assembly;
        if (AssemblyName.ReferenceMatchesDefinition(name, engine.GetName())) return engine;
        return AssemblyName.ReferenceMatchesDefinition(name, tests.GetName()) ? tests : null;
    }

    [UnmanagedCallersOnly]
    internal static int Run(delegate* unmanaged[Cdecl]<ulong, uint, nint, delegate* unmanaged[Cdecl]<nint, uint, void*, int>, int> take,
        delegate* unmanaged[Cdecl]<nint, nint, ulong, ulong, int> checkpoint, nint context, nint selector, nint artifacts)
    {
        try
        {
            GraphicsProbe.TakeFromHost = take;
            GraphicsSnapshotFixture.Checkpoint = checkpoint;
            GraphicsSnapshotFixture.Context = context;
            NativeArtifactDirectory = Marshal.PtrToStringUTF8(artifacts);
            AssemblyLoadContext.Default.Resolving += ResolveHostedAssembly;
            var image = Environment.ProcessPath ?? throw new InvalidOperationException("missing test executable path");
            var selected = Marshal.PtrToStringUTF8(selector);
            var args = Arguments(image, selected);
            typeof(GraphicsTestHost).Assembly.EntryPoint!.Invoke(null, [args]);
            return 0;
        }
        catch (TargetInvocationException error)
        {
            Console.Error.WriteLine(error.InnerException ?? error);
            return 1;
        }
        catch (Exception error)
        {
            Console.Error.WriteLine(error);
            return 1;
        }
        finally
        {
            AssemblyLoadContext.Default.Resolving -= ResolveHostedAssembly;
            NativeArtifactDirectory = null;
            GraphicsProbe.TakeFromHost = null;
            GraphicsSnapshotFixture.Checkpoint = null;
            GraphicsSnapshotFixture.Context = 0;
        }
    }

    private static string[] Arguments(string image, string? selector)
    {
        if (selector is null) return [image];
        var test = ManagedTestCatalog.Discover().Single(test => test.Metadata.Name == selector && test.Metadata.TypedGraphics);
        return test.Metadata.Library == LibraryUse.After ? [selector, image] : [image, selector];
    }
}
