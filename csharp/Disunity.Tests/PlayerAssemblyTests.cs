using System.Buffers.Binary;
using System.Reflection;
using System.Reflection.Metadata;
using System.Reflection.Metadata.Ecma335;
using System.Reflection.PortableExecutable;
using System.Runtime.CompilerServices;
using System.Runtime.Loader;
using Disunity.Hosting;
using UnityEngine.Events;
using UnityEngine.Rendering.Universal;

/// <summary>
/// Hosting a built player's assemblies, with synthetic stand-ins: a <c>UnityEngine.TestModule</c>
/// whose types Disunity.Engine implements publicly (<c>GameObject</c>, <c>Light2D</c> with its
/// nested <c>LightType</c>, generic <c>UnityEvent`1</c>), implements internally
/// (<c>IPersistentCalls</c>) or lacks, and a game assembly that uses them.
/// </summary>
internal static class PlayerAssemblyTests
{
    private const string Module = "UnityEngine.TestModule";
    private static readonly Assembly Engine = typeof(DisunityHost).Assembly;

    private static readonly string[] Implemented =
    {
        "UnityEngine.GameObject",
        "UnityEngine.Rendering.Universal.Light2D",
        "UnityEngine.Events.UnityEvent`1",
        "Unity.TLS.LowLevel.Binding",
    };

    [ManagedTest("PlayerAssemblyTests.Run", Library = LibraryUse.Before, InFullRun = true, Order = 64)]

    public static void Run()
    {
        EngineModuleNames();
        ReadsDefinedAndForwardedTypes();
        ForwardsOnlyPublicImplementedTypes();
        ResolvesGameReferencesThroughFacades();
        ResolvesListedNamesForOneContextAndLeavesOthersToDotNet();
        ReportsMissingTypesAndMembers();
        LoadsEveryListedAssemblyInOrderAndReportsTheMissing();
        ResolvesHostLibrariesOnlyForNamesNeitherListedNorShipped();
        ResolvesHostLibrariesForFrameworkFacadeForwards();
        Console.WriteLine("PASS: player module facades, assembly resolution and missing engine API report");
        ClearsTheThirtyTwoBitRequirementOnlyOnIlOnlyImages();
        LoadsAListedIlOnlyImageFlaggedThirtyTwoBitRequired();
        Console.WriteLine("PASS: a listed IL-only image flagged 32-bit-required loads from a copy without the flag, and the file stays as shipped");
    }

    /// <summary>A synthetic IL-only image with its CLI header flags changed by <paramref name="set"/> and <paramref name="clear"/>.</summary>
    private static byte[] Flagged(string name, CorFlags set, CorFlags clear)
    {
        var image = new SyntheticAssembly(name).Build();
        int offset;
        CorFlags flags;
        using (var reader = new PEReader(new MemoryStream(image, writable: false)))
        {
            var cor = reader.PEHeaders.CorHeader!;
            Require(cor.Flags.HasFlag(CorFlags.ILOnly), "a synthetic image is IL-only");
            offset = reader.PEHeaders.CorHeaderStartOffset + 16;
            flags = (cor.Flags | set) & ~clear;
        }
        BinaryPrimitives.WriteUInt32LittleEndian(image.AsSpan(offset, sizeof(uint)), (uint)flags);
        return image;
    }

    private static CorFlags FlagsOf(byte[] image)
    {
        using var reader = new PEReader(new MemoryStream(image, writable: false));
        return reader.PEHeaders.CorHeader!.Flags;
    }

    private static void ClearsTheThirtyTwoBitRequirementOnlyOnIlOnlyImages()
    {
        var directory = Directory.CreateTempSubdirectory("player-images");
        try
        {
            string Write(string name, byte[] image)
            {
                var path = Path.Combine(directory.FullName, name + ".dll");
                File.WriteAllBytes(path, image);
                return path;
            }
            var plain = Write("Plain", Flagged("Plain", 0, 0));
            Require(PlayerImages.WithoutThirtyTwoBitRequirement(plain) is null, "an image without the flag loads from its file");
            var required = Flagged("Required", CorFlags.Requires32Bit, 0);
            var copy = PlayerImages.WithoutThirtyTwoBitRequirement(Write("Required", required));
            Require(copy is not null && FlagsOf(copy) == CorFlags.ILOnly,
                $"an IL-only image flagged 32-bit-required gets a copy flagged IL-only, got {(copy is null ? "none" : FlagsOf(copy))}");
            var differing = Enumerable.Range(0, required.Length).Count(i => required[i] != copy![i]);
            Require(copy!.Length == required.Length && differing == 1, $"only the flag byte changes, {differing} bytes differ");
            var mixed = Write("Mixed", Flagged("Mixed", CorFlags.Requires32Bit, CorFlags.ILOnly));
            Require(PlayerImages.WithoutThirtyTwoBitRequirement(mixed) is null, "an image that is not IL-only keeps its flag");
        }
        finally
        {
            directory.Delete(recursive: true);
        }
    }

    private static void LoadsAListedIlOnlyImageFlaggedThirtyTwoBitRequired()
    {
        WithManagedDirectory(directory =>
        {
            var shipped = Flagged("Flagged.Compiler", CorFlags.Requires32Bit, 0);
            var path = Path.Combine(directory, "Flagged.Compiler.dll");
            File.WriteAllBytes(path, shipped);
            var context = new AssemblyLoadContext("player", isCollectible: true);
            var player = new PlayerAssemblies(directory, Engine, new[] { "Flagged.Compiler" });
            player.Attach(context);
            var reports = new List<string>();
            var loaded = player.LoadListed(reports.Add);
            Require(loaded == 1 && reports.Count == 0, $"the flagged image loads, got {loaded}: {string.Join(" | ", reports)}");
            var assembly = context.Assemblies.Single(a => a.GetName().Name == "Flagged.Compiler");
            Require(assembly.Location.Length == 0, $"the assembly loads from the copy, not the file: {assembly.Location}");
            Require(File.ReadAllBytes(path).SequenceEqual(shipped), "the shipped file is left as it was");
            return context;
        });
    }

    private static void Require(bool condition, string message)
    {
        if (!condition) throw new InvalidOperationException(message);
    }

    private static byte[] TestModule()
    {
        var module = new SyntheticAssembly(Module);
        module.DefineClass("UnityEngine", "GameObject");
        module.DefineClass("UnityEngine.Rendering.Universal", "Light2D");
        module.DefineClass("UnityEngine.Events", "UnityEvent`1");
        module.DefineClass("UnityEngine.Events", "IPersistentCalls");
        module.DefineClass("UnityEngine", "NotImplementedThing");
        module.DefineInternalClass("Unity.TLS.LowLevel", "Binding");
        module.DefineInternalClass("UnityEngine", "InternalOnlyThing");
        return module.Build();
    }

    /// <summary>A game assembly with fields of the module's types and member references to them.</summary>
    private static byte[] Game()
    {
        var game = new SyntheticAssembly("Game");
        var module = game.Reference(Module);
        var gameObject = game.TypeRef(module, "UnityEngine", "GameObject");
        var light = game.TypeRef(module, "UnityEngine.Rendering.Universal", "Light2D");
        var lightType = game.NestedTypeRef(light, "LightType");
        var unityEvent = game.TypeRef(module, "UnityEngine.Events", "UnityEvent`1");
        var missing = game.TypeRef(module, "UnityEngine", "NotImplementedThing");
        var internalType = game.TypeRef(module, "UnityEngine.Events", "IPersistentCalls");
        var listedMissing = game.TypeRef(game.Reference("Listed.Missing"), "Listed", "Thing");
        game.DefineClass("Game", "Holder",
            SyntheticField.Class("owner", gameObject),
            SyntheticField.Value("lightType", lightType),
            SyntheticField.GenericOfInt("changed", unityEvent),
            SyntheticField.Class("thing", missing),
            SyntheticField.Class("calls", internalType),
            SyntheticField.Class("listed", listedMissing));
        var setActive = new BlobBuilder();
        new BlobEncoder(setActive).MethodSignature(isInstanceMethod: true).Parameters(1,
            result => result.Void(), parameters => parameters.AddParameter().Type().Boolean());
        game.MemberRef(gameObject, "SetActive", setActive);
        game.MethodRef(gameObject, "SetActive", 3);
        game.MethodRef(gameObject, "DoesNotExist", 0);
        game.FieldRef(gameObject, "missingField");
        game.MethodRef(missing, "Anything", 0);
        // A nested type of an implemented type, and one of a missing type.
        game.NestedTypeRef(gameObject, "NotNested");
        game.NestedTypeRef(missing, "Inner");
        return game.Build();
    }

    private static void EngineModuleNames()
    {
        foreach (var name in new[] { "UnityEngine", "UnityEngine.CoreModule", Module })
            Require(ModuleFacades.IsEngineModule(name), $"{name} is an engine module");
        foreach (var name in new[] { "UnityEngine.UI", "Unity.Burst", "Assembly-CSharp", "UnityEngineModule" })
            Require(!ModuleFacades.IsEngineModule(name), $"{name} is not an engine module");
    }

    private static void ReadsDefinedAndForwardedTypes()
    {
        var module = ModuleFacades.Read(new MemoryStream(TestModule()));
        Require(module.Name.Name == Module, "module name is read");
        Require(module.Types.Count == 7 && module.Types[0] == "UnityEngine.GameObject" && module.Types.Contains("Unity.TLS.LowLevel.Binding"),
            "defined types are read, internal ones included and <Module> excluded: " + string.Join(", ", module.Types));

        // UnityEngine.dll defines nothing and forwards its types to the module assemblies.
        var forwarding = new SyntheticAssembly("UnityEngine");
        forwarding.Forward(forwarding.Reference("UnityEngine.CoreModule"), "UnityEngine", "GameObject");
        var read = ModuleFacades.Read(new MemoryStream(forwarding.Build()));
        Require(read.Types.SequenceEqual(new[] { "UnityEngine.GameObject" }), "forwarded types are read");
    }

    private static void ForwardsOnlyPublicImplementedTypes()
    {
        var module = ModuleFacades.Read(new MemoryStream(TestModule()));
        var forwarded = ModuleFacades.Implemented(module, Engine);
        Require(forwarded.SequenceEqual(Implemented), "forwarded: " + string.Join(", ", forwarded));
        Require(!ModuleFacades.Forwards(Engine, "UnityEngine.Events.IPersistentCalls"), "an internal type is not forwarded");
        Require(forwarded.Contains("Unity.TLS.LowLevel.Binding") && !forwarded.Contains("UnityEngine.InternalOnlyThing"),
            "a module's internal type is forwarded when the engine defines it publicly");
        Require(ModuleFacades.Forwards(Engine, "Unity.TLS.LowLevel.Binding+unitytls_client_config"), "its public nested types are forwarded");
        Require(ModuleFacades.Forwards(Engine, "UnityEngine.Rendering.Universal.Light2D+LightType"), "a public nested type is forwarded");
    }

    private static void ResolvesGameReferencesThroughFacades()
    {
        WithManagedDirectory(directory =>
        {
            var holder = LoadHolder(directory, out var context);
            Require(FieldType(holder, "owner") == typeof(UnityEngine.GameObject), "a game field binds to Disunity.Engine's type");
            Require(FieldType(holder, "lightType") == typeof(Light2D.LightType), "a nested type forwards with its enclosing type");
            Require(FieldType(holder, "changed") == typeof(UnityEvent<int>), "a generic type forwards");
            RequireTypeLoadFailure(holder, "thing", "NotImplementedThing");
            RequireTypeLoadFailure(holder, "calls", "IPersistentCalls");
            return context;
        });
    }

    private static void ResolvesListedNamesForOneContextAndLeavesOthersToDotNet()
    {
        WithManagedDirectory(directory =>
        {
            // A listed package with a framework-like name, and Mono class libraries the player
            // ships without listing them.
            File.WriteAllBytes(Path.Combine(directory, "System.Package.dll"), new SyntheticAssembly("System.Package").Build());
            File.WriteAllBytes(Path.Combine(directory, "System.Core.dll"), new SyntheticAssembly("System.Core").Build());
            File.WriteAllBytes(Path.Combine(directory, "mscorlib.dll"), new SyntheticAssembly("mscorlib").Build());
            var context = new AssemblyLoadContext("player", isCollectible: true);
            var player = new PlayerAssemblies(directory, Engine, new[] { "Game", "System.Package", "Listed.Missing" });
            player.Attach(context);
            var first = player.Resolve(context, new AssemblyName(Module));
            Require(first is not null && ReferenceEquals(first, player.Resolve(context, new AssemblyName(Module))),
                "a module's facade is built once per context");
            Require(player.Resolve(context, new AssemblyName("System.Package"))?.GetName().Name == "System.Package",
                "a listed assembly loads from Managed whatever its name");
            Require(player.Resolve(context, new AssemblyName("System.Core")) is null, "an unlisted class library is left to .NET");
            Require(player.Resolve(context, new AssemblyName("mscorlib")) is null, "mscorlib is left to .NET");
            Require(player.Resolve(context, new AssemblyName("UnityEngine.AbsentModule")) is null, "an engine module the player lacks stays unresolved");
            try
            {
                player.Resolve(context, new AssemblyName("Listed.Missing"));
                throw new InvalidOperationException("a listed assembly the player lacks must fail by name");
            }
            catch (FileNotFoundException error) when (error.Message.Contains("Listed.Missing.dll")) { }
            // The same failure when the runtime asks while loading a game type that uses it.
            var holder = context.LoadFromAssemblyName(new AssemblyName("Game")).GetType("Game.Holder", throwOnError: true)!;
            try
            {
                _ = FieldType(holder, "listed");
                throw new InvalidOperationException("a type from a listed assembly the player lacks must not load");
            }
            catch (FileNotFoundException error) when (error.Message.Contains("Listed.Missing")) { }
            var other = new AssemblyLoadContext("other", isCollectible: true);
            try
            {
                player.Attach(other);
                throw new InvalidOperationException("a second context must be rejected");
            }
            catch (InvalidOperationException error) when (error.Message.Contains("one load context")) { }
            other.Unload();
            return context;
        });
    }

    private static void LoadsEveryListedAssemblyInOrderAndReportsTheMissing()
    {
        WithManagedDirectory(directory =>
        {
            File.WriteAllBytes(Path.Combine(directory, "System.Package.dll"), new SyntheticAssembly("System.Package").Build());
            File.WriteAllBytes(Path.Combine(directory, "Broken.dll"), [1, 2, 3, 4]);
            var context = new AssemblyLoadContext("player", isCollectible: true);
            var player = new PlayerAssemblies(directory, Engine, new[] { "Listed.Missing", "System.Package", "Broken", "Game" });
            try
            {
                player.LoadListed(_ => { });
                throw new InvalidOperationException("loading before a context is attached must fail");
            }
            catch (InvalidOperationException error) when (error.Message.Contains("attached")) { }
            player.Attach(context);
            Require(!context.Assemblies.Any(a => a.GetName().Name is "Game" or "System.Package"), "nothing listed loads before LoadListed");
            var reports = new List<string>();
            var loaded = player.LoadListed(reports.Add);
            Require(loaded == 2, $"the two shipped .NET images load, got {loaded}");
            var names = context.Assemblies.Select(a => a.GetName().Name).ToList();
            Require(names.IndexOf("System.Package") is >= 0 and var package && names.IndexOf("Game") > package,
                $"listed assemblies load in the listed order: {string.Join(", ", names)}");
            Require(AppDomain.CurrentDomain.GetAssemblies().Any(a => a.GetName().Name == "Game"),
                "a loaded player assembly is visible to code that enumerates the domain's assemblies");
            Require(reports.Count == 2 && reports[0].Contains("Listed.Missing") && reports[1].Contains("Broken"),
                $"each listed assembly that cannot load is reported by name, in order: {string.Join(" | ", reports)}");
            return context;
        });
    }

    private static void ResolvesHostLibrariesOnlyForNamesNeitherListedNorShipped()
    {
        WithManagedDirectory(directory =>
        {
            var host = Directory.CreateDirectory(Path.Combine(directory, "host")).FullName;
            // A library only the host carries, a listed name both carry, an unlisted name both carry
            // (the player's copy is built for its own runtime), and an engine module only the host has.
            File.WriteAllBytes(Path.Combine(host, "Host.Library.dll"), new SyntheticAssembly("Host.Library").Build());
            File.WriteAllBytes(Path.Combine(host, "System.Package.dll"), new SyntheticAssembly("System.Package").Build());
            File.WriteAllBytes(Path.Combine(directory, "System.Package.dll"), new SyntheticAssembly("System.Package").Build());
            File.WriteAllBytes(Path.Combine(host, "System.Core.dll"), new SyntheticAssembly("System.Core").Build());
            File.WriteAllBytes(Path.Combine(directory, "System.Core.dll"), new SyntheticAssembly("System.Core").Build());
            File.WriteAllBytes(Path.Combine(host, "UnityEngine.HostModule.dll"), new SyntheticAssembly("UnityEngine.HostModule").Build());
            var context = new AssemblyLoadContext("player", isCollectible: true);
            var player = new PlayerAssemblies(directory, Engine, new[] { "Game", "System.Package" }, hostLibraries: host);
            player.Attach(context);

            var library = player.Resolve(context, new AssemblyName("Host.Library"));
            Require(library?.GetName().Name == "Host.Library" && library.Location == Path.Combine(host, "Host.Library.dll"),
                "a name neither listed nor shipped loads from the host's library directory");
            Require(ReferenceEquals(library, player.Resolve(context, new AssemblyName("Host.Library"))) && context.Assemblies.Contains(library),
                "the host library loads into the player's context once");

            var listed = player.Resolve(context, new AssemblyName("System.Package"));
            Require(listed?.Location == Path.Combine(directory, "System.Package.dll"), "a listed name still resolves from Managed");
            Require(player.Resolve(context, new AssemblyName("System.Core")) is null, "a name the player ships stays with .NET");
            Require(player.Resolve(context, new AssemblyName("UnityEngine.HostModule")) is null, "an engine module the player lacks is not taken from the host");
            Require(player.Resolve(context, new AssemblyName(Module)) is { } facade && facade.GetName().Name == Module, "an engine module the player ships still gets its facade");
            Require(player.Resolve(context, new AssemblyName("Absent.Library")) is null, "a name nobody has stays unresolved");
            Require(player.Resolve(context, new AssemblyName("Listed.Missing")) is null, "an unlisted name is not mistaken for a missing listed one");

            var without = new AssemblyLoadContext("without", isCollectible: true);
            var bare = new PlayerAssemblies(directory, Engine, new[] { "Game" });
            bare.Attach(without);
            Require(bare.Resolve(without, new AssemblyName("Host.Library")) is null, "no host directory leaves the name to .NET");
            without.Unload();
            return context;
        });
    }

    private static void ResolvesHostLibrariesForFrameworkFacadeForwards()
    {
        WithManagedDirectory(directory =>
        {
            var host = Directory.CreateDirectory(Path.Combine(directory, "host")).FullName;
            foreach (var name in new[] { "Host.Library", "System.Package", "System.Core", "Disunity.Engine", "UnityEngine.HostModule", "Listed.Elsewhere" })
                File.WriteAllBytes(Path.Combine(host, name + ".dll"), new SyntheticAssembly(name).Build());
            File.WriteAllBytes(Path.Combine(directory, "System.Package.dll"), new SyntheticAssembly("System.Package").Build());
            File.WriteAllBytes(Path.Combine(directory, "System.Core.dll"), new SyntheticAssembly("System.Core").Build());
            var player = new PlayerAssemblies(directory, Engine, new[] { "Game", "System.Package", "Listed.Elsewhere" }, hostLibraries: host);
            var context = new AssemblyLoadContext("default stand-in", isCollectible: true);

            // The framework's own facades (System.Configuration) forward types to these libraries inside the
            // default context, which the player context never sees, so the default context asks the same rules.
            var library = player.ResolveHostLibrary(context, new AssemblyName("Host.Library"));
            Require(library?.Location == Path.Combine(host, "Host.Library.dll") && context.Assemblies.Contains(library),
                "a name neither listed nor shipped loads from the host's library directory into the asking context");
            foreach (var skipped in new[] { "System.Package", "Listed.Elsewhere", "System.Core", "Disunity.Engine", "UnityEngine.HostModule", Module, "Absent.Library" })
                Require(player.ResolveHostLibrary(context, new AssemblyName(skipped)) is null, $"{skipped} is not a host library for the asking context");
            Require(new PlayerAssemblies(directory, Engine, new[] { "Game" }).ResolveHostLibrary(context, new AssemblyName("Host.Library")) is null,
                "no host directory leaves the name to .NET");

            // Served, the default context itself finds a host library it could not resolve. The default context
            // never unloads, so this name is used by this check only and the directory removal may only warn on Windows.
            File.WriteAllBytes(Path.Combine(host, "Host.DefaultServed.dll"), new SyntheticAssembly("Host.DefaultServed").Build());
            var served = new AssemblyName("Host.DefaultServed");
            try
            {
                AssemblyLoadContext.Default.LoadFromAssemblyName(served);
                throw new InvalidOperationException("the default context must not find a host library before it is served");
            }
            catch (FileNotFoundException) { }
            player.ServeDefaultContext();
            var loaded = AssemblyLoadContext.Default.LoadFromAssemblyName(served);
            Require(ReferenceEquals(AssemblyLoadContext.GetLoadContext(loaded), AssemblyLoadContext.Default),
                "a served default context loads the host library into itself");
            return context;
        });
    }

    private static void ReportsMissingTypesAndMembers()
    {
        var report = PlayerApiReport.Build(new[] { ("Game", (Stream)new MemoryStream(Game())) }, Engine);
        var lines = report.Select(m => $"{m.Type} {m.Member ?? "-"} {string.Join(",", m.ReferencedBy)}").ToList();
        var expected = new[]
        {
            "UnityEngine.Events.IPersistentCalls - Game",
            "UnityEngine.GameObject instance DoesNotExist(): System.Void Game",
            "UnityEngine.GameObject instance SetActive(System.Int32, System.Int32, System.Int32): System.Void Game",
            "UnityEngine.GameObject missingField: System.Int32 Game",
            "UnityEngine.GameObject+NotNested - Game",
            "UnityEngine.NotImplementedThing - Game",
        };
        Require(lines.SequenceEqual(expected), "report:\n" + string.Join("\n", lines));
        Require(report.All(m => m.Module == Module), "entries name their module");
    }

    private static Type FieldType(Type holder, string field) =>
        holder.GetField(field)?.FieldType ?? throw new InvalidOperationException($"no field {field}");

    private static void RequireTypeLoadFailure(Type holder, string field, string type)
    {
        try
        {
            _ = FieldType(holder, field);
            throw new InvalidOperationException($"{field}: an engine type Disunity.Engine does not forward must not load");
        }
        catch (TypeLoadException error)
        {
            Require(error.Message.Contains(type), $"the failure names {type}: {error.Message}");
        }
    }

    private static Type LoadHolder(string directory, out AssemblyLoadContext context)
    {
        context = new AssemblyLoadContext("player", isCollectible: true);
        new PlayerAssemblies(directory, Engine, new[] { "Game" }).Attach(context);
        return context.LoadFromAssemblyName(new AssemblyName("Game")).GetType("Game.Holder", throwOnError: true)!;
    }

    /// <summary>
    /// Runs a test in a temporary Managed directory holding the test module and game, then
    /// unloads the context it returns and waits for collection, since Windows keeps loaded
    /// assembly files open until then.
    /// </summary>
    private static void WithManagedDirectory(Func<string, AssemblyLoadContext> test)
    {
        var managed = Directory.CreateTempSubdirectory("player-managed");
        try
        {
            var unloaded = RunAndUnload(managed.FullName, test);
            for (var attempt = 0; attempt < 10 && unloaded.IsAlive; attempt++)
            {
                GC.Collect();
                GC.WaitForPendingFinalizers();
            }
        }
        finally
        {
            try { managed.Delete(recursive: true); }
            catch (Exception error) when (error is IOException or UnauthorizedAccessException)
            {
                Console.Error.WriteLine($"could not remove {managed.FullName}: {error.Message}");
            }
        }
    }

    [MethodImpl(MethodImplOptions.NoInlining)]
    private static WeakReference RunAndUnload(string directory, Func<string, AssemblyLoadContext> test)
    {
        File.WriteAllBytes(Path.Combine(directory, Module + ".dll"), TestModule());
        File.WriteAllBytes(Path.Combine(directory, "Game.dll"), Game());
        var context = test(directory);
        context.Unload();
        return new WeakReference(context);
    }
}
