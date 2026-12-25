using System.Net;
using System.Net.Sockets;
using System.Reflection;
using System.Runtime.InteropServices;
using System.Runtime.Loader;
using Disunity.Hosting;

/// <summary>
/// A player's native plugin resolution: the search order for a library the runtime's default
/// probing does not find (the player's <c>Plugins</c> directories, then the engine's substitute,
/// then nothing), including a Mac app bundle's <c>PlugIns</c> and its bundle directories, with a
/// recording stand-in for the operating system's loader, and one real <c>DllImport</c> into the
/// silent Wwise library the engine library's directory holds.
/// </summary>
internal static class PlayerNativePluginTests
{
    private const string Wwise = "AkSoundEngine";
    private const string Plug = "Plug";
    private const string Arch = "x86_64";
    private const string AppleDtd = "http://www.apple.com/DTDs/PropertyList-1.0.dtd";
    private static readonly string MacData = Path.Combine("Game.app", "Contents", "Resources", "Data");
    private static readonly string MacPlugIns = Path.Combine("Game.app", "Contents", "PlugIns");

    [ManagedTest("PlayerNativePluginTests.Run", Library = LibraryUse.Before, InFullRun = true, Order = 69)]

    public static void Run()
    {
        FileNamesFollowThePlatform();
        foreach (var platform in Enum.GetValues<NativePlatform>()) SearchOrder(platform);
        DefaultProbingComesFirst();
        UnknownNamesStayUnresolved();
        ABrokenLibraryFileFailsWithItsPath();
        SubstituteNeedsItsDirectory();
        ExtraDirectoriesComeAfterThePlayerAndTheSubstitute();
        ExtraDirectoriesSearchTheArchitectureSubdirectoryFirst();
        ExtraDirectoriesKeepTheirListedOrder();
        ExtraDirectoriesLeaveUnknownNamesUnresolved();
        LoadedGameAssembliesGetTheResolver();
        MacPlugInsBundlesLoadTheirNamedExecutable();
        ATrailingSeparatorStillFindsPlugIns();
        MacPlugInsPlainFilesLoad();
        MacPlayerDirectoriesKeepTheirOrder();
        ExtraBundleDirectoriesLoadTheirExecutable();
        BrokenBundlesFailWithoutTheSubstitute();
        DataOutsideAnAppBundleIgnoresPlugIns();
        ThePlistDtdIsNotFetched();
        Console.WriteLine("PASS: player native plugin search order, substitutes and failures");
    }

    [ManagedTest("PlayerNativePluginTests.RunImport", Library = LibraryUse.Before, InFullRun = true, Order = 70)]

    public static void RunImport()
    {
        var substitutes = GraphicsTestHost.NativeArtifactDirectory ?? DisunityHost.NativeLibraryDirectory ?? throw new InvalidOperationException("the engine library is configured");
        var data = Directory.CreateTempSubdirectory("player-data");
        try
        {
            var lines = new List<string>();
            var plugins = new PlayerNativePlugins(data.FullName, substitutes, lines.Add);
            plugins.Register(typeof(PlayerNativePluginTests).Assembly);
            Require(Imports.CSharp_IsInitialized() == 0, "the silent Wwise library reports zero for IsInitialized");
            Require(Imports.CSharp_AK_INVALID_AUDIO_OBJECT_ID_get() == 0, "a ulong entry point reports zero");
            Imports.CSharp_AkAudioSettings_uNumSamplesPerFrame_set(0, 1024);
            Require(lines.Count == 1 && lines[0].Contains(Wwise) && lines[0].Contains("silent"),
                "one line names the library and that it is silent: " + string.Join("|", lines));
        }
        finally { data.Delete(recursive: true); }
        Console.WriteLine("PASS: a player assembly's AkSoundEngine imports bind to the silent Wwise library");
    }

    private static void Require(bool condition, string message)
    {
        if (!condition) throw new InvalidOperationException(message);
    }

    private static void FileNamesFollowThePlatform()
    {
        Require(PlayerNativePlugins.FileNames("Plug", NativePlatform.Windows).SequenceEqual(new[] { "Plug.dll" }), "Windows names");
        Require(PlayerNativePlugins.FileNames("Plug", NativePlatform.Linux).SequenceEqual(new[] { "libPlug.so", "Plug.so" }), "Linux names");
        Require(PlayerNativePlugins.FileNames("Plug", NativePlatform.MacOs).SequenceEqual(new[] { "Plug.bundle", "libPlug.dylib", "Plug.dylib" }),
            "macOS names");
        Require(PlayerNativePlugins.Substitutes.Count == 1 && PlayerNativePlugins.Substitutes[Wwise] == "worldrunner_silent_wwise",
            "AkSoundEngine has the silent Wwise substitute");
    }

    private static void SearchOrder(NativePlatform platform)
    {
        using var scratch = new Scratch(platform);
        var arch = scratch.Plugin(Path.Combine("Plugins", Arch), Wwise);
        var flat = scratch.Plugin("Plugins", Wwise);
        var substitute = scratch.Substitute();
        var plugins = scratch.Plugins();
        var assembly = typeof(PlayerNativePluginTests).Assembly;
        Require(plugins.Resolve(Wwise, assembly, null) == scratch.Loader.Handle(arch), $"{platform}: Plugins/{Arch} comes first");
        File.Delete(arch);
        var second = scratch.Plugins();
        Require(second.Resolve(Wwise, assembly, null) == scratch.Loader.Handle(flat), $"{platform}: Plugins comes second");
        File.Delete(flat);
        var third = scratch.Plugins();
        Require(third.Resolve(Wwise, assembly, null) == scratch.Loader.Handle(substitute), $"{platform}: the substitute comes last");
        Require(third.Resolve(Wwise, assembly, null) == scratch.Loader.Handle(substitute), $"{platform}: the substitute stays resolved");
        Require(scratch.Lines.Count == 1 && scratch.Lines[0].Contains(Wwise) && scratch.Lines[0].Contains("silent"),
            $"{platform}: one log line per library: " + string.Join("|", scratch.Lines));
        Require(scratch.Loader.Loaded.Count(path => path == substitute) == 1, $"{platform}: the substitute loads once");
    }

    private static void DefaultProbingComesFirst()
    {
        using var scratch = new Scratch(PlayerNativePlugins.CurrentPlatform);
        scratch.Plugin("Plugins", Wwise);
        scratch.Substitute();
        scratch.Loader.Probed = 77;
        var handle = scratch.Plugins().Resolve(Wwise, typeof(PlayerNativePluginTests).Assembly, null);
        Require(handle == 77 && scratch.Loader.Loaded.Count == 0 && scratch.Lines.Count == 0,
            "a library default probing finds is used as it is, with no search and no log");
    }

    private static void UnknownNamesStayUnresolved()
    {
        using var scratch = new Scratch(PlayerNativePlugins.CurrentPlatform);
        scratch.Substitute();
        Require(scratch.Plugins().Resolve("NoSuchPlugin", typeof(PlayerNativePluginTests).Assembly, null) == 0,
            "a name with no plugin file and no substitute resolves to zero");
        Require(scratch.Loader.Loaded.Count == 0 && scratch.Lines.Count == 0, "nothing loads and nothing is logged for it");
    }

    private static void ABrokenLibraryFileFailsWithItsPath()
    {
        using var scratch = new Scratch(PlayerNativePlugins.CurrentPlatform);
        var broken = scratch.Plugin("Plugins", Wwise);
        scratch.Substitute();
        scratch.Loader.Broken.Add(broken);
        try
        {
            scratch.Plugins().Resolve(Wwise, typeof(PlayerNativePluginTests).Assembly, null);
            throw new InvalidOperationException("a plugin file that does not load must fail, not fall back to the substitute");
        }
        catch (DllNotFoundException error)
        {
            Require(error.Message.Contains(broken) && error.Message.Contains("bad image") && error.InnerException is BadImageFormatException,
                "the failure names the path and the cause: " + error.Message);
        }
    }

    private static void SubstituteNeedsItsDirectory()
    {
        using var scratch = new Scratch(PlayerNativePlugins.CurrentPlatform);
        scratch.Substitute();
        var none = new PlayerNativePlugins(scratch.Data, null, scratch.Lines.Add, scratch.Loader, scratch.Platform, Arch);
        Require(none.Resolve(Wwise, typeof(PlayerNativePluginTests).Assembly, null) == 0, "no substitute directory, no substitute");
    }

    private static void ExtraDirectoriesComeAfterThePlayerAndTheSubstitute()
    {
        using var scratch = new Scratch(PlayerNativePlugins.CurrentPlatform);
        var own = scratch.Plugin("Plugins", Wwise);
        var extra = scratch.ExtraPlugin(Arch, Wwise);
        var substitute = scratch.Substitute();
        var assembly = typeof(PlayerNativePluginTests).Assembly;
        Require(scratch.Plugins().Resolve(Wwise, assembly, null) == scratch.Loader.Handle(own), "a library the player ships wins over an extra directory");
        File.Delete(own);
        Require(scratch.Plugins().Resolve(Wwise, assembly, null) == scratch.Loader.Handle(substitute), "the engine's substitute wins over an extra directory");
        Require(!scratch.Loader.Loaded.Contains(extra), "the extra library is not loaded when the substitute serves the name");
        Require(scratch.Lines.Count == 1 && scratch.Lines[0].Contains("silent"), "only the substitute is logged: " + string.Join("|", scratch.Lines));
    }

    private static void ExtraDirectoriesSearchTheArchitectureSubdirectoryFirst()
    {
        using var scratch = new Scratch(PlayerNativePlugins.CurrentPlatform);
        var own = scratch.Plugin("Plugins", Plug);
        var extraArch = scratch.ExtraPlugin(Arch, Plug);
        var extraFlat = scratch.ExtraPlugin("", Plug);
        var assembly = typeof(PlayerNativePluginTests).Assembly;
        Require(scratch.Plugins().Resolve(Plug, assembly, null) == scratch.Loader.Handle(own), "a library the player ships wins over an extra directory");
        Require(scratch.Lines.Count == 0, "a player-shipped library logs nothing: " + string.Join("|", scratch.Lines));
        File.Delete(own);
        var plugins = scratch.Plugins();
        Require(plugins.Resolve(Plug, assembly, null) == scratch.Loader.Handle(extraArch), "the extra directory's arch subdirectory comes before its top level");
        Require(plugins.Resolve(Plug, assembly, null) == scratch.Loader.Handle(extraArch), "an extra library stays resolved");
        Require(scratch.Lines.Count == 1 && scratch.Lines[0].Contains(Plug) && scratch.Lines[0].Contains(extraArch),
            "one line names the library and the extra file: " + string.Join("|", scratch.Lines));
        Require(scratch.Loader.Loaded.Count(path => path == extraArch) == 1, "the extra library loads once");
        File.Delete(extraArch);
        Require(scratch.Plugins().Resolve(Plug, assembly, null) == scratch.Loader.Handle(extraFlat), "the extra directory's top level comes second");
        File.Delete(extraFlat);
        Require(scratch.Plugins().Resolve(Plug, assembly, null) == 0, "with no library anywhere the name stays unresolved");
    }

    private static void ExtraDirectoriesKeepTheirListedOrder()
    {
        using var scratch = new Scratch(PlayerNativePlugins.CurrentPlatform);
        var first = scratch.ExtraPlugin("", Plug, "first");
        var second = scratch.ExtraPlugin("", Plug, "second");
        var plugins = scratch.Plugins("second", "first");
        Require(plugins.Resolve(Plug, typeof(PlayerNativePluginTests).Assembly, null) == scratch.Loader.Handle(second), "the first listed extra directory wins");
        Require(first != second && !scratch.Loader.Loaded.Contains(first), "a later extra directory is not loaded");
    }

    private static void ExtraDirectoriesLeaveUnknownNamesUnresolved()
    {
        using var scratch = new Scratch(PlayerNativePlugins.CurrentPlatform);
        scratch.ExtraPlugin(Arch, Plug);
        Require(scratch.Plugins().Resolve("NoSuchPlugin", typeof(PlayerNativePluginTests).Assembly, null) == 0,
            "a name absent from the player, the extra directories and the substitutes resolves to zero");
        Require(scratch.Loader.Loaded.Count == 0 && scratch.Lines.Count == 0, "nothing loads and nothing is logged for it");
    }

    private static void LoadedGameAssembliesGetTheResolver()
    {
        using var scratch = new Scratch(PlayerNativePlugins.CurrentPlatform);
        var managed = Path.Combine(scratch.Data, "Managed");
        Directory.CreateDirectory(managed);
        File.WriteAllBytes(Path.Combine(managed, "Game.dll"), new SyntheticAssembly("Game").Build());
        var context = new AssemblyLoadContext("native-plugins", isCollectible: true);
        try
        {
            var player = new PlayerAssemblies(managed, typeof(DisunityHost).Assembly, new[] { "Game" }, scratch.Plugins());
            player.Attach(context);
            var game = player.Resolve(context, new AssemblyName("Game")) ?? throw new InvalidOperationException("Game resolves");
            var registered = false;
            try { System.Runtime.InteropServices.NativeLibrary.SetDllImportResolver(game, (_, _, _) => 0); }
            catch (InvalidOperationException) { registered = true; }
            Require(registered, "a game assembly the player loads must have the player's native resolver set");
        }
        finally { context.Unload(); }
    }

    private static void MacPlugInsBundlesLoadTheirNamedExecutable()
    {
        using var scratch = new Scratch(NativePlatform.MacOs, MacData);
        var same = scratch.Bundle(Path.Combine(MacPlugIns, Wwise + ".bundle"), Wwise);
        var other = scratch.Bundle(Path.Combine(MacPlugIns, "steam_api.bundle"), "libsteam_api.dylib");
        var plugins = scratch.Plugins();
        var assembly = typeof(PlayerNativePluginTests).Assembly;
        Require(plugins.Resolve(Wwise, assembly, null) == scratch.Loader.Handle(same), "a PlugIns bundle loads its executable");
        Require(plugins.Resolve("steam_api", assembly, null) == scratch.Loader.Handle(other), "CFBundleExecutable names the file to load");
        Require(scratch.Lines.Count == 0, "a player-shipped library logs nothing: " + string.Join("|", scratch.Lines));
    }

    private static void ATrailingSeparatorStillFindsPlugIns()
    {
        using var scratch = new Scratch(NativePlatform.MacOs, MacData + Path.DirectorySeparatorChar);
        var executable = scratch.Bundle(Path.Combine(MacPlugIns, Plug + ".bundle"), Plug);
        var handle = scratch.Plugins().Resolve(Plug, typeof(PlayerNativePluginTests).Assembly, null);
        Require(handle != 0 && handle == scratch.Loader.Handle(executable), "a data directory with a trailing separator is in its app bundle");
    }

    private static void MacPlugInsPlainFilesLoad()
    {
        using var scratch = new Scratch(NativePlatform.MacOs, MacData);
        var bundle = scratch.Touch(Path.Combine(MacPlugIns, "lib_burst_generated.bundle"));
        var dylib = scratch.Touch(Path.Combine(MacPlugIns, "libPlug.dylib"));
        var plugins = scratch.Plugins();
        var assembly = typeof(PlayerNativePluginTests).Assembly;
        var first = plugins.Resolve("lib_burst_generated", assembly, null);
        Require(first != 0 && first == scratch.Loader.Handle(bundle), "a bundle that is a file loads as it is");
        var second = plugins.Resolve(Plug, assembly, null);
        Require(second != 0 && second == scratch.Loader.Handle(dylib), "a lib*.dylib in PlugIns loads");
    }

    private static void MacPlayerDirectoriesKeepTheirOrder()
    {
        using var scratch = new Scratch(NativePlatform.MacOs, MacData);
        var data = scratch.Plugin("Plugins", Wwise);
        var archBundle = Path.Combine(MacPlugIns, Arch, Wwise + ".bundle");
        var flatBundle = Path.Combine(MacPlugIns, Wwise + ".bundle");
        var arch = scratch.Bundle(archBundle, Wwise);
        var flat = scratch.Bundle(flatBundle, Wwise);
        var substitute = scratch.Substitute();
        scratch.ExtraPlugin("", Wwise);
        var assembly = typeof(PlayerNativePluginTests).Assembly;
        Require(scratch.Plugins().Resolve(Wwise, assembly, null) == scratch.Loader.Handle(data), "the data directory's Plugins comes before PlugIns");
        File.Delete(data);
        var second = scratch.Plugins().Resolve(Wwise, assembly, null);
        Require(second != 0 && second == scratch.Loader.Handle(arch), $"PlugIns/{Arch} comes before PlugIns");
        Directory.Delete(scratch.Under(archBundle), recursive: true);
        var third = scratch.Plugins().Resolve(Wwise, assembly, null);
        Require(third == scratch.Loader.Handle(flat), "PlugIns comes before the substitute and the extra directories");
        Require(scratch.Lines.Count == 0, "a player-shipped library logs nothing: " + string.Join("|", scratch.Lines));
        Directory.Delete(scratch.Under(flatBundle), recursive: true);
        Require(scratch.Plugins().Resolve(Wwise, assembly, null) == scratch.Loader.Handle(substitute), "the substitute follows PlugIns");
    }

    private static void ExtraBundleDirectoriesLoadTheirExecutable()
    {
        using var scratch = new Scratch(NativePlatform.MacOs);
        var bundle = Path.Combine("extra", Plug + ".bundle");
        var executable = scratch.Bundle(bundle, "libPlug.dylib");
        var assembly = typeof(PlayerNativePluginTests).Assembly;
        var handle = scratch.Plugins().Resolve(Plug, assembly, null);
        Require(handle != 0 && handle == scratch.Loader.Handle(executable), "an extra directory's bundle loads its executable");
        Require(scratch.Lines.Count == 1 && scratch.Lines[0].Contains(executable),
            "one line names the extra executable: " + string.Join("|", scratch.Lines));
        File.Delete(executable);
        var error = Expect.Catch<DllNotFoundException>(() => scratch.Plugins().Resolve(Plug, assembly, null), "a broken extra bundle");
        Require(error.Message.Contains(scratch.Under(bundle)) && error.Message.Contains("does not exist"),
            "the failure names the bundle and the cause: " + error.Message);
    }

    private static void BrokenBundlesFailWithoutTheSubstitute()
    {
        static string Executable(string name) => $"<key>CFBundleExecutable</key><string>{name}</string>";
        // Info.plist's entries (null for no Info.plist), the file under Contents/MacOS and the cause the failure names.
        var cases = new (string? Entries, string Binary, string Cause)[]
        {
            (null, Wwise, "no Contents/Info.plist"),
            ("<key>CFBundleExecutable</key><string>", Wwise, "cannot be read"),
            ($"<key>CFBundleName</key><string>{Wwise}</string>", Wwise, "no CFBundleExecutable"),
            ("<key>CFBundleExecutable</key><true/>", Wwise, "no CFBundleExecutable"),
            (Executable("sub/Exe"), "sub/Exe", "is not a file name"),
            (Executable("sub\\Exe"), "sub\\Exe", "is not a file name"),
            (Executable("Exe..old"), "Exe..old", "is not a file name"),
            (Executable("Absent"), Wwise, "does not exist"),
        };
        foreach (var (entries, binary, cause) in cases)
        {
            using var scratch = new Scratch(NativePlatform.MacOs, MacData);
            var bundle = Path.Combine(MacPlugIns, Wwise + ".bundle");
            scratch.Touch(Path.Combine(bundle, "Contents", "MacOS", binary));
            if (entries is not null) scratch.Plist(bundle, entries);
            scratch.Substitute();
            var error = Expect.Catch<DllNotFoundException>(
                () => scratch.Plugins().Resolve(Wwise, typeof(PlayerNativePluginTests).Assembly, null), cause);
            Require(error.Message.Contains(scratch.Under(bundle)) && error.Message.Contains(cause),
                $"the failure names the bundle and '{cause}': {error.Message}");
            Require(scratch.Loader.Loaded.Count == 0 && scratch.Lines.Count == 0, $"{cause}: the substitute is not loaded");
        }
    }

    private static void DataOutsideAnAppBundleIgnoresPlugIns()
    {
        var layouts = new[]
        {
            ("Game_Data", "PlugIns"),
            (Path.Combine("Game", "Contents", "Resources", "Data"), Path.Combine("Game", "Contents", "PlugIns")),
        };
        foreach (var (data, plugIns) in layouts)
        {
            using var scratch = new Scratch(NativePlatform.MacOs, data);
            scratch.Touch(Path.Combine(plugIns, Plug + ".bundle"));
            Require(scratch.Plugins().Resolve(Plug, typeof(PlayerNativePluginTests).Assembly, null) == 0 && scratch.Loader.Loaded.Count == 0,
                $"{data} is in no app bundle, so {plugIns} is not searched");
        }
    }

    private static void ThePlistDtdIsNotFetched()
    {
        using var scratch = new Scratch(NativePlatform.MacOs, MacData);
        var listener = new TcpListener(IPAddress.Loopback, 0);
        listener.Start();
        try
        {
            var dtd = $"http://127.0.0.1:{((IPEndPoint)listener.LocalEndpoint).Port}/PropertyList-1.0.dtd";
            var executable = scratch.Bundle(Path.Combine(MacPlugIns, Plug + ".bundle"), Plug, dtd);
            var handle = scratch.Plugins().Resolve(Plug, typeof(PlayerNativePluginTests).Assembly, null);
            Require(handle != 0 && handle == scratch.Loader.Handle(executable), "a plist with a DOCTYPE is read");
            Require(!listener.Pending(), "the plist's DTD is never fetched");
        }
        finally { listener.Stop(); }
    }

    /// <summary>The binding's declarations, as a game assembly would declare them.</summary>
    private static class Imports
    {
        [DllImport(Wwise)] internal static extern int CSharp_IsInitialized();
        [DllImport(Wwise)] internal static extern ulong CSharp_AK_INVALID_AUDIO_OBJECT_ID_get();
        [DllImport(Wwise)] internal static extern void CSharp_AkAudioSettings_uNumSamplesPerFrame_set(nint settings, uint value);
    }

    /// <summary>A loader that gives each path its own handle and fails for the paths marked broken.</summary>
    private sealed class RecordingLoader : INativeLoader
    {
        private readonly Dictionary<string, nint> _handles = new();
        public nint Probed;
        public List<string> Loaded { get; } = new();
        public HashSet<string> Broken { get; } = new();

        public nint Handle(string path) => _handles.TryGetValue(path, out var handle) ? handle : throw new InvalidOperationException($"{path} never loaded");

        public nint Probe(string name, Assembly assembly, DllImportSearchPath? searchPath) => Probed;

        public nint Load(string path)
        {
            if (Broken.Contains(path)) throw new BadImageFormatException("bad image");
            Loaded.Add(path);
            return _handles[path] = 1000 + _handles.Count;
        }
    }

    /// <summary>A temporary player data directory and substitute directory.</summary>
    private sealed class Scratch : IDisposable
    {
        private readonly DirectoryInfo _root = Directory.CreateTempSubdirectory("player-native");
        private readonly string _data;
        public NativePlatform Platform { get; }
        public RecordingLoader Loader { get; } = new();
        public List<string> Lines { get; } = new();
        /// <summary>Normalized as the resolver normalizes it, which on Windows expands a short temporary path.</summary>
        private string Root => Path.GetFullPath(_root.FullName);
        public string Data => Under(_data);
        private string Engine => Under("engine");

        public Scratch(NativePlatform platform, string data = "Game_Data")
        {
            Platform = platform;
            _data = data;
        }

        public string Under(string relative) => Path.Combine(Root, relative);

        /// <summary>Creates the file <paramref name="relative"/> and returns its path.</summary>
        public string Touch(string relative)
        {
            var path = Under(relative);
            Directory.CreateDirectory(Path.GetDirectoryName(path)!);
            File.WriteAllBytes(path, new byte[] { 0 });
            return path;
        }

        /// <summary>Creates the bundle directory <paramref name="bundle"/> and returns the executable its Info.plist names.</summary>
        public string Bundle(string bundle, string executable, string dtd = AppleDtd)
        {
            Plist(bundle, $"<key>CFBundleExecutable</key><string>{executable}</string>", dtd);
            return Touch(Path.Combine(bundle, "Contents", "MacOS", executable));
        }

        public void Plist(string bundle, string entries, string dtd = AppleDtd) => File.WriteAllText(
            Touch(Path.Combine(bundle, "Contents", "Info.plist")),
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n" +
            $"<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"{dtd}\">\n" +
            $"<plist version=\"1.0\"><dict>{entries}</dict></plist>\n");

        /// <summary>The resolver, with extra directories <c>extra</c> (the one default directory when none are named).</summary>
        public PlayerNativePlugins Plugins(params string[] extra) =>
            new(Data, Engine, Lines.Add, Loader, Platform, Arch, (extra.Length == 0 ? new[] { "extra" } : extra).Select(ExtraDirectory).ToArray());

        private string ExtraDirectory(string name) => Under(name);

        /// <summary>Creates the platform's first file name for <paramref name="name"/> under the extra directory
        /// <paramref name="directory"/> (default <c>extra</c>) and <paramref name="relative"/>.</summary>
        public string ExtraPlugin(string relative, string name, string directory = "extra") =>
            Create(Path.Combine(ExtraDirectory(directory), relative), name);

        /// <summary>Creates the platform's first file name for <paramref name="name"/> under <paramref name="relative"/>.</summary>
        public string Plugin(string relative, string name) => Create(Path.Combine(Data, relative), name);

        public string Substitute() => Create(Engine, PlayerNativePlugins.Substitutes[Wwise]);

        private string Create(string directory, string name)
        {
            Directory.CreateDirectory(directory);
            var path = Path.Combine(directory, PlayerNativePlugins.FileNames(name, Platform)[0]);
            File.WriteAllBytes(path, new byte[] { 0 });
            return path;
        }

        /// <summary>Removes the directories. Windows keeps a loaded assembly's file open until its
        /// context is collected, so a file that stays locked is reported and left to the temp cleaner.</summary>
        public void Dispose()
        {
            for (var attempt = 0; attempt < 10; attempt++)
            {
                try { _root.Delete(recursive: true); return; }
                catch (Exception error) when (error is IOException or UnauthorizedAccessException)
                {
                    GC.Collect();
                    GC.WaitForPendingFinalizers();
                    if (attempt == 9) Console.Error.WriteLine($"could not remove {_root.FullName}: {error.Message}");
                }
            }
        }
    }
}
